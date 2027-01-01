#[cfg(windows)]
#[path = "horizon_player/output.rs"]
mod output;
#[cfg(feature = "scripting")]
#[path = "horizon_player/dap.rs"]
mod dap;
#[cfg(feature = "scripting")]
#[path = "horizon_player/driver.rs"]
mod driver;
#[path = "horizon_player/game.rs"]
mod game;
#[cfg(feature = "scripting")]
#[path = "horizon_player/repeat.rs"]
mod repeat;
#[cfg(feature = "scripting")]
#[path = "horizon_player/kept_inputs.rs"]
mod kept_inputs;
#[cfg(feature = "scripting")]
#[path = "horizon_player/scene_test.rs"]
mod scene_test;
#[cfg(feature = "scripting")]
#[path = "horizon_player/watch.rs"]
mod watch;

use std::{
    cell::RefCell,
    env,
    path::PathBuf,
    process::ExitCode,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use horizon::{
    GameEngine, LocalBridge, RenderJob,
    assets2d::{SceneAssets, standard_snapshot_codecs},
    bridge::{self, BridgeMessage, HelloMessage},
    content::{DiskSource, OverlaySource},
    scene::{World, WorldSnapshot},
    scene2d::Scene2D,
};

#[cfg(feature = "scripting")]
use horizon::{
    camera::{ActiveCamera2D, Camera2D},
    core::Rect,
    gameplay::{
        DirFiles, FieldOverride, GameplayHost, Pack, Place, ProjectFiles, Question, Reloaded, ReplayChange, SavedState, ScriptProject,
        ScriptSource, ScriptTier, TickInput, TimeTravelStatus, TrailPose, build_native_image_for, native_entry, native_image,
        parse_manifest_actions,
    },
    glam::{Affine2, Vec2},
    hidl::Value,
    scene::EntityId,
    scene2d::{EditorCamera2D, Pick, Pick2D},
};

#[cfg(feature = "scripting")]
use game::entry_scene_from_manifest;
#[cfg(feature = "scripting")]
use hidl_compiler::packages::{Code, Purpose, Settings};
use game::{Files, Game, Player, Progress};

const USAGE: &str = "Usage: horizon-player [--project DIR] [--scene PATH] [--from ENTITY] [--pack FILE.hpak] [--bridge ENDPOINT [--no-window]] [--unsaved FOLDER] [--headless-ticks N] [--render FOLDER [--size WxH] [--fps N] [--frames N] [--after TIME] [--scale N]] [--verify-replay N] [--repeat FILE [--sums-every N] [--keep-state TICK]] [--scene-test NAME [--test-limit TIME]] [--keep-inputs FILE] [--play-inputs FILE] [--code machine|interpreted] [--history TIME] [--history-memory MB] [--snapshots true|false] [--wait-for-debugger] [--dap] [--watch] [--emit-hni FILE] [--emit-shaders FILE]\n  --code, --history, --history-memory and --snapshots override the run and build blocks of the project.\n  --code          machine or interpreted. Interpreted scripts run without native code and are much slower\n  --history       time an editor or debugger can rewind, for example 30s. 0s turns it off. Without an editor or\n                  debugger, the history is only kept if this option is set\n  --history-memory  memory limit of the history in MB. The oldest entries are removed first\n  --snapshots     whether an editor can save and load snapshots of the game\n  --from          spawn the entity tagged player at this entity of the scene, for example StartNorth\n                  or Yard.StartNorth\n  --render        render frames and sound to this folder without a window. Default: 30 frames at 1920x1080 and\n                  60 fps, change with --frames, --size and --fps. --after sets the time before the first frame.\n                  The UI scales with the resolution (1 at 1080p), --scale sets a different factor\n  --no-window     with --bridge: run without a window. Ticks and frames only run when requested over the bridge\n  --unsaved       with --project: files in this folder replace project files with the same path. Used by editors\n                  for unsaved text\n  --wait-for-debugger  with --bridge: wait up to 10 s for the breakpoints of a debugger before the first tick\n  --dap           use the Debug Adapter Protocol on stdin and stdout and wait for the debugger\n  --watch         with --project: hot-reload scripts, textures, sounds and models when files are saved. Reports\n                  to stderr\n  --repeat        with --headless-ticks: play with generated input. The first run writes FILE, later runs compare\n                  against it\n  --scene-test    with --scene: run this script test without a window, like `hidl test`, and print the result.\n                  Limited to 60s or --test-limit. No limit with --dap\n  --keep-inputs   record input to this file, tick by tick, for --play-inputs. Text in hidden fields is not\n                  recorded\n  --play-inputs   replay a recorded input file with the same random seed, then hand over control\n  --emit-hni      write a NativeAOT image of the scripts for this CPU architecture and exit. The game loads it\n                  from __hpak__/native/<arch>.hni\n  --emit-shaders  write the recently compiled DX12 shaders and exit. Shipped as\n                  shaders.dxil next to the executable, they shorten the first start";

#[derive(Clone)]
struct Options {
    project: Option<PathBuf>,
    pack: Option<PathBuf>,
    scene: Option<String>,
    bridge: Option<String>,
    /// Whoever is behind the bridge plays it, and nobody sees it.
    no_window: bool,
    /// Files that stand for those of the project.
    unsaved: Option<PathBuf>,
    /// The file that takes what the program prints, when nobody could see it.
    log: Option<PathBuf>,
    /// The entity whoever plays begins at.
    #[cfg(feature = "scripting")]
    from: Option<String>,
    headless_ticks: Option<u32>,
    /// The frames that are written without a window.
    render: Option<RenderJob>,
    verify_replay: Option<u32>,
    // Of these four, what isn't given is as the project says.
    /// How far one can go back, and how much memory that may take.
    #[cfg(feature = "scripting")]
    history: Option<Duration>,
    #[cfg(feature = "scripting")]
    history_memory: Option<usize>,
    /// Whether an editor can save snapshots of the game.
    #[cfg(feature = "scripting")]
    snapshots: Option<bool>,
    /// Whether machine code is made of the scripts.
    #[cfg(feature = "scripting")]
    code: Option<Code>,
    #[cfg(feature = "scripting")]
    wait_for_debugger: bool,
    /// The debugger is at standard input and output.
    #[cfg(feature = "scripting")]
    dap: bool,
    /// Saved files come into the game that runs.
    #[cfg(feature = "scripting")]
    watch: bool,
    #[cfg(feature = "scripting")]
    emit_hni: Option<PathBuf>,
    /// The file, how many ticks lie between two sums, and the tick whose state is kept.
    #[cfg(feature = "scripting")]
    repeat: Option<(PathBuf, u32, Option<u32>)>,
    /// The file that says what was pressed, for a run that is played again.
    #[cfg(feature = "scripting")]
    keep_inputs: Option<PathBuf>,
    /// The file of such a run, which is played as it was.
    #[cfg(feature = "scripting")]
    play_inputs: Option<PathBuf>,
    /// The name of a test in the scene, and how long it may take.
    #[cfg(feature = "scripting")]
    scene_test: Option<(String, Duration)>,
    #[cfg(all(feature = "nanite", target_os = "windows"))]
    emit_shaders: Option<PathBuf>,
}

impl Options {
    /// Whether somebody plays the game in a window.
    fn has_window(&self) -> bool {
        self.headless_ticks.is_none() && self.render.is_none() && !self.no_window
    }
    /// Whether it runs a test of a scene.
    #[cfg(any(windows, target_os = "linux"))]
    fn is_a_test(&self) -> bool {
        #[cfg(feature = "scripting")]
        return self.scene_test.is_some();
        #[cfg(not(feature = "scripting"))]
        false
    }
    /// Whether its frames are drawn, in a window or into files.
    fn draws(&self) -> bool {
        self.headless_ticks.is_none() && !self.no_window
    }
    /// Whether an editor or a debugger is there from the start.
    #[cfg(feature = "scripting")]
    fn is_looked_into(&self) -> bool {
        self.bridge.is_some() || self.dap
    }
}

fn options() -> Result<Option<Options>, String> {
    let mut project = None;
    let mut pack = None;
    let mut scene = None;
    let mut bridge = None;
    #[cfg(feature = "scripting")]
    let mut from = None;
    let mut headless_ticks = None;
    let mut render = None;
    // The folder is told apart from these, which may come before it.
    let mut frames = RenderJob { folder: PathBuf::new(), size: [1920, 1080], scale: None, fps: 60.0, frames: 30, after: 0.0 };
    let mut of_frames = None;
    let mut verify_replay = None;
    let (mut no_window, mut unsaved) = (false, None);
    #[cfg(feature = "scripting")]
    let (mut wait_for_debugger, mut dap, mut watch, mut emit_hni) = (false, false, false, None);
    #[cfg(feature = "scripting")]
    let (mut repeat, mut sums_every, mut keep_state) = (None, 600, None);
    #[cfg(feature = "scripting")]
    let (mut scene_test, mut test_limit) = (None, Duration::from_secs(60));
    #[cfg(feature = "scripting")]
    let (mut keep_inputs, mut play_inputs) = (None, None);
    #[cfg(feature = "scripting")]
    let (mut history, mut history_memory, mut snapshots, mut code) = (None, None, None, None);
    #[cfg_attr(not(all(feature = "nanite", target_os = "windows")), allow(unused_mut))]
    let mut emit_shaders: Option<PathBuf> = None;
    let mut args = env::args_os().skip(1);
    while let Some(argument) = args.next() {
        if argument == "--help" || argument == "-h" {
            return Ok(None);
        }
        if argument == "--no-window" {
            no_window = true;
            continue;
        }
        #[cfg(feature = "scripting")]
        if argument == "--wait-for-debugger" {
            wait_for_debugger = true;
            continue;
        }
        #[cfg(feature = "scripting")]
        if argument == "--dap" {
            (dap, wait_for_debugger) = (true, true);
            continue;
        }
        #[cfg(feature = "scripting")]
        if argument == "--watch" {
            watch = true;
            continue;
        }
        let key = argument.to_str().ok_or("arguments must be UTF-8")?;
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {key}"))?;
        if key == "--project" {
            project = Some(PathBuf::from(value));
            continue;
        }
        if key == "--unsaved" {
            unsaved = Some(PathBuf::from(value));
            continue;
        }
        if key == "--pack" {
            pack = Some(PathBuf::from(value));
            continue;
        }
        if key == "--render" {
            render = Some(PathBuf::from(value));
            continue;
        }
        #[cfg(feature = "scripting")]
        if key == "--emit-hni" {
            emit_hni = Some(PathBuf::from(value));
            continue;
        }
        #[cfg(feature = "scripting")]
        if key == "--keep-inputs" {
            keep_inputs = Some(PathBuf::from(value));
            continue;
        }
        #[cfg(feature = "scripting")]
        if key == "--play-inputs" {
            play_inputs = Some(PathBuf::from(value));
            continue;
        }
        #[cfg(feature = "scripting")]
        if key == "--repeat" {
            repeat = Some(PathBuf::from(value));
            continue;
        }
        #[cfg(all(feature = "nanite", target_os = "windows"))]
        if key == "--emit-shaders" {
            emit_shaders = Some(PathBuf::from(value));
            continue;
        }
        let value = value
            .into_string()
            .map_err(|_| format!("the value of {key} must be UTF-8"))?;
        match key {
            "--scene" => scene = Some(value),
            "--bridge" => bridge = Some(value),
            #[cfg(feature = "scripting")]
            "--from" => from = Some(value),
            "--headless-ticks" => {
                headless_ticks = Some(value.parse().map_err(|_| "invalid value for --headless-ticks")?)
            }
            "--verify-replay" => {
                verify_replay = Some(value.parse().map_err(|_| "invalid value for --verify-replay")?)
            }
            #[cfg(feature = "scripting")]
            "--sums-every" => sums_every = value.parse().map_err(|_| "invalid number of ticks")?,
            "--size" | "--fps" | "--frames" | "--after" | "--scale" => {
                frame_option(&mut frames, key, &value)?;
                of_frames = Some(key.to_owned());
            }
            #[cfg(feature = "scripting")]
            "--history" => {
                let time = seconds(&value).filter(|time| time.as_secs_f64() <= 600.0);
                history = Some(time.ok_or("--history expects a duration such as 30s or 1500ms, at most 600s. 0s disables the history")?);
            }
            #[cfg(feature = "scripting")]
            "--history-memory" => {
                let mb: usize = value.parse().ok().filter(|mb| (1..=65_536).contains(mb)).ok_or("--history-memory expects a number of megabytes from 1 to 65536")?;
                history_memory = Some(mb << 20);
            }
            #[cfg(feature = "scripting")]
            "--snapshots" => snapshots = Some(value.parse().map_err(|_| "--snapshots expects true or false")?),
            #[cfg(feature = "scripting")]
            "--code" => code = Some(Code::parse(&value).ok_or("--code expects machine or interpreted")?),
            #[cfg(feature = "scripting")]
            "--keep-state" => keep_state = Some(value.parse().map_err(|_| "invalid tick")?),
            #[cfg(feature = "scripting")]
            "--scene-test" => scene_test = Some(value),
            #[cfg(feature = "scripting")]
            "--test-limit" => test_limit = hidl_compiler::packages::test_limit(&value).map_err(|why| format!("--test-limit {why}"))?,
            _ => return Err(format!("unknown argument {key}")),
        }
    }
    let is_rendered = render.is_some();
    if let Some(folder) = render {
        #[cfg(feature = "scripting")]
        let is_looked_into = dap || watch;
        #[cfg(not(feature = "scripting"))]
        let is_looked_into = false;
        if headless_ticks.is_some() || bridge.is_some() || is_looked_into {
            return Err("--render can't be combined with --headless-ticks, --bridge, --dap or --watch".into());
        }
        frames.folder = folder;
    } else if let Some(key) = of_frames {
        return Err(format!("{key} requires --render"));
    }
    if no_window && (bridge.is_none() || headless_ticks.is_some()) {
        return Err("--no-window requires --bridge, which controls the ticks".into());
    }
    if unsaved.is_some() && project.is_none() {
        return Err("--unsaved requires --project".into());
    }
    if verify_replay.is_some() && headless_ticks.is_none() {
        return Err("--verify-replay requires --headless-ticks".into());
    }
    #[cfg(feature = "scripting")]
    if repeat.is_some() && headless_ticks.is_none() {
        return Err("--repeat requires --headless-ticks".into());
    }
    #[cfg(feature = "scripting")]
    if scene_test.is_some() {
        // With --no-window somebody lets it run tick by tick and looks into it meanwhile.
        if scene.is_none() || !no_window && (headless_ticks.is_some() || is_rendered || bridge.is_some() || watch) {
            return Err("--scene-test requires --scene and can't be combined with --headless-ticks, --bridge or --watch. --no-window and --dap are allowed".into());
        }
        if !no_window {
            // It has no window and nobody plays, and it runs until the test is over.
            headless_ticks = Some(0);
        }
    }
    #[cfg(feature = "scripting")]
    if watch && (project.is_none() || bridge.is_some() || dap) {
        return Err("--watch requires --project and can't be combined with --bridge or --dap".into());
    }
    if project.is_some() && pack.is_some() {
        return Err("use either --project or --pack, not both".into());
    }
    if project.is_none() && pack.is_none() && emit_shaders.is_none() {
        #[cfg(feature = "scripting")]
        {
            if let Some(found) = Pack::beside_executable() {
                pack = Some(found);
            } else {
                return Err(
                    "missing --project or --pack (no game.hpak next to the executable)".into(),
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
        no_window,
        unsaved,
        log: None,
        #[cfg(feature = "scripting")]
        from,
        headless_ticks,
        render: Some(frames).filter(|frames| !frames.folder.as_os_str().is_empty()),
        verify_replay,
        #[cfg(feature = "scripting")]
        history,
        #[cfg(feature = "scripting")]
        history_memory,
        #[cfg(feature = "scripting")]
        snapshots,
        #[cfg(feature = "scripting")]
        code,
        #[cfg(feature = "scripting")]
        wait_for_debugger,
        #[cfg(feature = "scripting")]
        dap,
        #[cfg(feature = "scripting")]
        watch,
        #[cfg(feature = "scripting")]
        emit_hni,
        #[cfg(feature = "scripting")]
        repeat: repeat.map(|file| (file, sums_every, keep_state)),
        #[cfg(feature = "scripting")]
        keep_inputs,
        #[cfg(feature = "scripting")]
        play_inputs,
        #[cfg(feature = "scripting")]
        scene_test: scene_test.map(|name| (name, test_limit)),
        #[cfg(all(feature = "nanite", target_os = "windows"))]
        emit_shaders,
    }))
}

/// A time such as 30s or 1500ms.
fn seconds(text: &str) -> Option<Duration> {
    let (number, unit) = match text.strip_suffix("ms") {
        Some(number) => (number, 0.001),
        None => (text.strip_suffix('s')?, 1.0),
    };
    Duration::try_from_secs_f64(number.parse::<f64>().ok()? * unit).ok()
}

/// What stands beside `--render`.
fn frame_option(frames: &mut RenderJob, key: &str, value: &str) -> Result<(), String> {
    let above_zero = |number: Option<f64>| number.filter(|number| number.is_finite() && *number > 0.0);
    match key {
        "--size" => {
            let sides = value.split_once('x').and_then(|(width, height)| Some([width.parse().ok()?, height.parse().ok()?]));
            frames.size = sides.filter(|sides| !sides.contains(&0)).ok_or("--size expects a size in pixels such as 3840x2160")?;
        }
        "--fps" => frames.fps = above_zero(value.parse().ok()).ok_or("--fps expects a number")?,
        "--frames" => frames.frames = value.parse().ok().filter(|count| *count > 0).ok_or("--frames expects a number")?,
        "--after" => frames.after = seconds(value).ok_or("--after expects a duration such as 2s or 500ms")?.as_secs_f64(),
        _ => frames.scale = Some(above_zero(value.parse().ok()).ok_or("--scale expects a number such as 1 or 1.5")? as f32),
    }
    Ok(())
}

/// The cooked models of a 3D game stay in the file and are read from there.
#[cfg(feature = "scripting")]
fn open_pack(path: &std::path::Path) -> std::io::Result<Pack> {
    #[cfg(feature = "nanite")]
    let stays = |name: &str| name.starts_with(horizon::assets3d::CACHE_DIRECTORY);
    #[cfg(not(feature = "nanite"))]
    let stays = |_: &str| false;
    Pack::open_leaving(path, stays)
}

/// The folder in the user's cache that stands for the project of a pack with 3D scenes. The cooked files seem to be in
/// it and stay in the pack, so a game with gigabytes of them starts at once. Models that come as they are get copied,
/// and what is cooked from them is kept there, as is a file of the pack that had to be mended. The name says what is
/// in the pack, so a new version of the game has another folder. Nothing for a pack without 3D.
#[cfg(all(feature = "nanite", feature = "scripting"))]
fn models_of(pack: &Pack, file: &std::path::Path, games: &std::path::Path) -> std::io::Result<Option<PathBuf>> {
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
    for path in &files {
        // A cooked file is called by what is in it, and reading gigabytes at every start takes seconds.
        let named = is_cooked(path) && !path.ends_with(PACKED_INDEX);
        let bytes = if named { Vec::new() } else { pack.read(path)? };
        name.update(&(path.len() as u64).to_le_bytes()).update(path.as_bytes());
        name.update(&(bytes.len() as u64).to_le_bytes()).update(&bytes);
    }
    let folder = games.join(&*name.finalize().to_hex());
    let whole = folder.join(".whole");
    if !whole.exists() {
        std::fs::create_dir_all(&folder)?;
        for path in files.iter().filter(|path| !is_cooked(path)) {
            let to = folder.join(path);
            std::fs::create_dir_all(to.parent().unwrap_or(&folder))?;
            pack.unpack(path, &to)?;
        }
        // Written last, so that a start that was cut short is made again.
        std::fs::write(whole, "")?;
    }
    horizon::assets3d::ship(&folder, file, pack.left());
    Ok(Some(folder))
}

/// Puts one of the files of the pack into `folder`, where it counts before the one in the pack. For one that could not be
/// read. Whoever still reads the old one can.
#[cfg(all(feature = "nanite", feature = "scripting"))]
fn unpack_again(pack: &std::path::Path, folder: &std::path::Path, file: &std::path::Path) -> bool {
    let Ok(name) = file.strip_prefix(folder) else { return false };
    let name = name.to_string_lossy().replace('\\', "/");
    let new = file.with_extension("tmp");
    if file.parent().is_none_or(|folder| std::fs::create_dir_all(folder).is_err()) {
        return false;
    }
    let done = open_pack(pack).and_then(|pack| pack.unpack(&name, &new)).and_then(|()| std::fs::rename(&new, file));
    if done.is_err() {
        _ = std::fs::remove_file(&new);
    }
    done.is_ok()
}

#[cfg(feature = "scripting")]
fn manifest_name(source: &str) -> Option<String> {
    let module = hidl_compiler::Module { path: "project.hor", source };
    hidl_compiler::packages::parse_manifest(module).ok().map(|manifest| manifest.name).filter(|name| !name.is_empty())
}

/// How long a game waits for the debugger it was started for.
#[cfg(feature = "scripting")]
const DEBUGGER_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(feature = "scripting")]
fn status_json(status: &TimeTravelStatus) -> bridge::json::Value {
    bridge::json::json!({
        "tick": status.tick,
        "paused": status.paused,
        "range": status.range.map(|(lo, hi)| [lo, hi]),
        "history": status.is_kept.then(|| bridge::json::json!({
            "seconds": status.window.map(|window| window.as_secs_f64()),
            "heldSeconds": status.held.as_secs_f64(),
            "bytes": status.bytes,
            "limitBytes": status.limit,
            "ticksPerSecond": status.pace.ticks_a_second,
            "meanMs": status.pace.mean.as_secs_f64() * 1000.0,
            "longestMs": status.pace.longest.as_secs_f64() * 1000.0,
            "differsAt": status.differs,
            "exactFrom": status.exact_from,
        })),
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
    found.ok_or_else(|| format!("entity {wanted} not found"))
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
                None => ActiveCamera2D::shown(world).map_or(default, |active| active.camera),
            };
            camera.screen_to_world(Vec2::new(x as f32, y as f32), viewport)
        }
        _ => return Err("pick_at requires 'world_x' and 'world_y', or 'x' and 'y'".into()),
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
fn place_json(place: &Place) -> bridge::json::Value {
    bridge::json::json!({ "path": place.path, "line": place.line, "function": place.function })
}

/// What was pressed, by the ticks in which it changed: `[{tick, held: [[action, value]…], said}]`. What an axis does in between
/// is left out unless it turns round.
#[cfg(feature = "scripting")]
fn pressed_json(ticks: &[(u64, Rc<TickInput>)]) -> bridge::json::Value {
    let mut last: Vec<(&str, f32)> = Vec::new();
    let mut told = Vec::new();
    for (tick, input) in ticks {
        // Where the mouse is matters only when something is pressed there.
        let is_place = |action: &str| ["look_x", "look_y", "pointer_x", "pointer_y"].contains(&action);
        let held = input.actions.iter().filter(|(action, axis, held, _)| (*held || axis.abs() > 0.05) && !is_place(action));
        let held: Vec<(&str, f32)> = held.map(|(action, axis, ..)| (action.as_str(), (axis * 10.0).round() / 10.0)).collect();
        let is_same = held.len() == last.len() && held.iter().zip(&last).all(|(now, before)| now.0 == before.0 && (now.1 > 0.0) == (before.1 > 0.0));
        if is_same && input.said.is_empty() && input.button.is_none() {
            continue;
        }
        let mut change = bridge::json::json!({ "tick": tick, "held": held.iter().map(|(action, value)| bridge::json::json!([action, value])).collect::<Vec<_>>() });
        if !input.said.is_empty() {
            change["layouts"] = input.said.iter().map(|said| said.name.as_str()).collect::<Vec<_>>().into();
        }
        told.push(change);
        last = held;
    }
    told.into()
}

#[cfg(feature = "scripting")]
fn state_name(args: &bridge::json::Value) -> Result<&str, String> {
    args.get("name").and_then(bridge::json::Value::as_str).ok_or_else(|| "missing 'name'".into())
}

#[cfg(feature = "scripting")]
fn state_json(host: &GameplayHost, state: &SavedState) -> bridge::json::Value {
    let refused = host.refuses_state(&state.name);
    bridge::json::json!({
        "name": state.name,
        "tick": state.tick,
        "scene": state.scene,
        "bytes": state.bytes,
        "madeMs": state.made,
        "fits": refused.is_none(),
        "why": refused,
        "inHistory": host.state_in_history(&state.name),
    })
}

/// All states, and those that are made when the tick is over.
#[cfg(feature = "scripting")]
fn states_json(host: &GameplayHost) -> bridge::json::Value {
    let there = host.states().map(|state| state_json(host, state));
    let coming = host.wanted_states().map(|name| bridge::json::json!({ "name": name, "pending": true }));
    bridge::json::json!({
        "status": status_json(&host.time_travel_status()),
        "states": there.chain(coming).collect::<Vec<_>>(),
    })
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
                "trail": trail_json(&host.entity_trail(world, entity)),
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
            // Now, or all steps would be heard together when the game goes on.
            host.play_sounds(world);
            host.take_rumble();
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
        "save_state" => {
            // None is for one that is made when the tick is over that a debugger holds.
            let made = host.save_state(world, state_name(args)?).map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "state": made.as_ref().map(|state| state_json(host, state)),
                "comesLater": made.is_none(),
            }))
        }
        "load_state" => {
            let keep = args.get("keepAs").and_then(bridge::json::Value::as_str);
            let loaded = host.exchange_state(world, state_name(args)?, keep).map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "state": state_json(host, &loaded),
                "note": host.holds_saves().then_some("Saving is disabled until the game is restarted. Otherwise the restored state would overwrite the progress of the player."),
            }))
        }
        "rename_state" => {
            let new = args.get("newName").and_then(bridge::json::Value::as_str).ok_or("missing 'newName'")?;
            let renamed = host.rename_state(state_name(args)?, new).map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "state": state_json(host, &renamed),
            }))
        }
        "delete_state" => {
            let name = state_name(args)?;
            match host.delete_state(name) {
                true => Ok(bridge::json::json!({ "status": status_json(&host.time_travel_status()) })),
                false => Err(format!("snapshot \"{name}\" not found")),
            }
        }
        "states" => Ok(states_json(host)),
        // Which line gave a value what it holds.
        "last_change" => {
            let expression = args.get("expression").and_then(bridge::json::Value::as_str).ok_or("missing 'expression'")?;
            let until = args.get("tick").and_then(bridge::json::Value::as_u64).unwrap_or(u64::MAX);
            let change = host.last_change(world, Question::new(expression)?, until).map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "change": change.map(|change| bridge::json::json!({
                    "tick": change.tick,
                    "before": change.before,
                    "after": change.after,
                    "writes": change.writes.iter().map(|write| bridge::json::json!({
                        "places": write.places.iter().map(place_json).collect::<Vec<_>>(),
                        "before": write.before,
                        "after": write.after,
                    })).collect::<Vec<_>>(),
                })),
            }))
        }
        // The last crash of a script, also if it was repaired since.
        "crash" => {
            let Some(fault) = host.crash().cloned() else { return Ok(bridge::json::json!({ "status": status_json(&host.time_travel_status()) })) };
            let ticks = args.get("ticks").and_then(bridge::json::Value::as_u64).unwrap_or(180);
            let stood = host.look_at_crash(world);
            let pressed = pressed_json(&host.pressed_before_crash(fault.tick.saturating_sub(ticks)));
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "fault": { "tick": fault.tick, "path": fault.path, "line": fault.line, "message": fault.message, "hook": fault.hook, "typeName": fault.type_name },
                "entity": fault.entity.and_then(|id| Some(world.entity(id)?.name.clone())),
                "stands": host.fault().is_some(),
                "why": stood.as_ref().err().map(ToString::to_string),
                "stack": stood.unwrap_or_default().iter().map(|stood| {
                    let mut place = place_json(&stood.place);
                    place["values"] = stood.values.iter().map(|(name, value)| [name.as_str(), value.as_str()]).collect::<Vec<_>>().into();
                    place
                }).collect::<Vec<_>>(),
                "pressed": pressed,
            }))
        }
        "try_again" => {
            let sources = match args.get("sources") {
                Some(_) => parse_sources(args)?,
                None => Vec::new(),
            };
            let from = args.get("tick").and_then(bridge::json::Value::as_u64).ok_or("missing 'tick'")?;
            let after = args.get("after").and_then(bridge::json::Value::as_u64).unwrap_or(0).min(36_000) as u32;
            let keeps = args.get("keeps").and_then(bridge::json::Value::as_bool).unwrap_or(false);
            let again = host.try_again(world, from, after, &sources, keeps).map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({
                "status": status_json(&host.time_travel_status()),
                "from": again.from,
                "crashed": again.crashed,
                "to": again.to,
                "fault": again.fault.map(|f| bridge::json::json!({ "tick": f.tick, "path": f.path, "line": f.line, "message": f.message })),
            }))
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
            // The game goes on while they compile, see `reloaded`.
            let save = host.save_scripts(&sources).map_err(|e| e.to_string())?;
            Ok(bridge::json::json!({ "status": status_json(&host.time_travel_status()), "save": save }))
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

/// Lets saved scripts that have been compiled take the place of those that run, and says how that went. A game that is
/// paused has no ticks that would do it. With `once` saves that were compiled together get one answer, for a person who reads
/// them. An editor waits for each.
#[cfg(feature = "scripting")]
fn reloaded(engine: &mut GameEngine, host: &mut GameplayHost, once: bool) -> Vec<BridgeMessage> {
    if host.is_reloading() {
        if let Some(world) = engine.scenes.world_mut() {
            host.finish_reloads(world);
        }
        // To look again soon, or to show what the new scripts do.
        engine.scenes.commands.request_redraw_after(std::time::Duration::from_millis(4));
    }
    let told = |done: Reloaded| {
        let report = done.result.as_ref().ok();
        BridgeMessage::ReloadResult(bridge::ReloadResult {
            request_id: Some(done.save as i64),
            paths: done.paths,
            kind: "scripts".into(),
            ok: done.is_taken,
            reloaded_count: report.map_or(0, |report| report.migrated.min(i32::MAX as usize) as i32),
            error: done.result.err().map(|why| why.to_string()),
            diagnostics: None,
        })
    };
    host.take_reloaded().into_iter().filter(|done| done.is_last || !once).map(told).collect()
}

/// Holds the game at the first moment of a scene until its models are there. Nothing collides with a model before that,
/// and ticks without a window go by so quickly that a character would fall through the ground.
#[cfg(feature = "nanite")]
fn wait_for_models(engine: &mut GameEngine) {
    use std::time::Instant;
    // For a large level that is cooked for the first time.
    const LONGEST: Duration = Duration::from_secs(900);
    let began = Instant::now();
    let paused = std::mem::replace(&mut engine.scenes.paused, true);
    loop {
        // The components of a scene that has just begun say what they need.
        engine.tick(0.0);
        if !engine.loads_models() || engine.exiting() {
            break;
        }
        if began.elapsed() > LONGEST {
            eprintln!("horizon-player: models still not loaded after {} s. Starting without them", LONGEST.as_secs());
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.scenes.paused = paused;
}

fn replay(
    options: &Options,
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
        // Only the first is kept whole, so that all of them have to be played again.
        host.keep_whole_every(u64::from(ticks) + 2);
        let start = host.tick();
        host.begin_tick(world, &TickInput::default())
            .map_err(|f| f.to_string())?;
        for _ in 0..ticks {
            host.step(world, dt, &TickInput::default())
                .map_err(|f| f.to_string())?;
        }
        // Compare the entire `WORLD` (HZWSNAP2) snapshot + `VM` heap/coroutine state image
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
        // The history gets to a tick by playing those before it again, and that has to be the same one too.
        host.rewind_to_tick(world, start + u64::from(ticks))?;
        if expected != state_bytes(&host, world)? {
            return Err(format!("the history leads to a different tick {} than the recorded one", start + u64::from(ticks)).into());
        }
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
        say(options, format_args!("replay verified over {ticks} ticks ({} identical world+vm bytes)", actual.len()));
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
    let bytes = actual.as_bytes().len();
    say(options, format_args!("replay verified over {ticks} ticks ({bytes} identical snapshot bytes)"));
    Ok(())
}

struct Loaded {
    engine: GameEngine,
    game: Scene2D<Player>,
    scope: SceneAssets,
    #[cfg(feature = "scripting")]
    gameplay: Option<Rc<RefCell<GameplayHost>>>,
    #[cfg(feature = "scripting")]
    repeat: Option<repeat::Repeat>,
    progress: Progress,
    dt: f32,
}

/// Why nobody knows which scene a project starts with.
#[cfg(feature = "scripting")]
fn why_no_scene(project: &std::path::Path) -> String {
    let path = project.join("project.hor");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return format!("'{}' isn't a project. It has no project.hor", project.display());
        }
        Err(error) => return format!("{}: {error}", path.display()),
    };
    let module = hidl_compiler::Module { path: "project.hor", source: &text };
    match hidl_compiler::packages::parse_manifest(module) {
        Ok(_) => format!("{} has no entry_scene, and --scene is missing", path.display()),
        Err(wrong) => {
            let line = 1 + text[..wrong.start.min(text.len())].matches('\n').count();
            format!("{}:{line}: {} {}", path.display(), wrong.code, wrong.message)
        }
    }
}

/// The scene of a project folder, as a path in it.
fn scene_in(project: &std::path::Path, scene: &str) -> Result<String, Box<dyn std::error::Error>> {
    let path = project.join(scene);
    let path = dunce::canonicalize(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let relative = path.strip_prefix(project).map_err(|_| "the scene path must be inside the project")?;
    Ok(relative.to_str().ok_or("the scene path must be UTF-8")?.replace('\\', "/"))
}

/// The stock presentation thread makes the window's device.
fn stock_player() -> bool {
    cfg!(target_os = "macos")
        || cfg!(windows) && std::env::var("HORIZON_TEST_STOCK_PLAYER").as_deref() == Ok("1")
}

/// The ordinary desktop host can start device creation while the project is read.
fn begin_graphics(options: &Options) {
    if options.render.is_some() || options.has_window() && !stock_player() {
        horizon::prepare_graphics();
    }
}

/// The files of a project with those before them that an editor hasn't written yet.
#[cfg(feature = "scripting")]
struct WithUnsaved {
    project: DirFiles,
    unsaved: Option<DirFiles>,
}

#[cfg(feature = "scripting")]
impl ProjectFiles for WithUnsaved {
    fn list(&self) -> Vec<String> {
        let mut all = self.project.list();
        if let Some(unsaved) = &self.unsaved {
            all.extend(unsaved.list());
            all.sort();
            all.dedup();
        }
        all
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        let unsaved = self.unsaved.as_ref().and_then(|unsaved| unsaved.read(path).ok());
        unsaved.map_or_else(|| self.project.read(path), Ok)
    }
}

fn load(options: &Options) -> Result<Loaded, Box<dyn std::error::Error>> {
    // Before anything is read, so that it hears what is wrong with the game.
    #[cfg(feature = "scripting")]
    let own_debugger = match options.dap && options.bridge.is_none() {
        true => Some(dap::link()?),
        false => None,
    };
    #[cfg(feature = "scripting")]
    let saved_files = match &options.project {
        Some(project) if options.watch => Some(watch::link(&dunce::canonicalize(project)?)?),
        _ => None,
    };
    #[cfg(feature = "nanite")]
    #[cfg_attr(not(feature = "scripting"), expect(unused_mut))]
    let mut models = options.project.clone();
    // Only the VM can reload scripts, and count their lines for the IDE behind a bridge.
    #[cfg(feature = "scripting")]
    let wants_native =
        options.code != Some(Code::Interpreted) && !options.is_looked_into() && !options.watch && options.scene_test.is_none();
    #[cfg(feature = "scripting")]
    let files = if let Some(pack_path) = &options.pack {
        let pack = open_pack(pack_path)?;
        // Without them the first start on a computer compiles for seconds, but only with DX12. The device looks for them
        // with its first shader.
        #[cfg(all(feature = "nanite", target_os = "windows"))]
        if let Some(shaders) = pack.get(horizon::graphics::shader_store::IN_A_PACK) {
            horizon::graphics::shader_store::ship(shaders);
        }
        begin_graphics(options);
        let mut files = Files::of_pack(&pack, options.scene.clone(), wants_native)?;
        if options.has_window() {
            files.keep_saves();
        }
        #[cfg(feature = "nanite")]
        {
            // Without a folder of the user's the game still starts, with its sky and lights.
            if let Ok(cache) = horizon::desktop::PlatformPaths::cache("Horizon") {
                models = models_of(&pack, pack_path, &cache.join("games"))?;
            }
        }
        files
    } else {
        let project = options.project.as_ref().ok_or("missing --project")?;
        begin_graphics(options);
        let project = dunce::canonicalize(project)?;
        let files = WithUnsaved { project: DirFiles(project.clone()), unsaved: options.unsaved.clone().map(DirFiles) };
        let scene = match &options.scene {
            Some(scene) => scene_in(&project, scene)?,
            None => entry_scene_from_manifest(&files).ok_or_else(|| why_no_scene(&project))?,
        };
        let manifest = files.read("project.hor").ok().and_then(|bytes| String::from_utf8(bytes).ok());
        let mut scripts = ScriptProject::scan(&files);
        // Trying a game doesn't write over what the published one has saved.
        scripts.saves = options.has_window().then(|| project.join(".hex/save.json"));
        Files {
            scene,
            name: manifest.as_deref().and_then(manifest_name),
            scripts,
            actions: manifest.as_deref().map(parse_manifest_actions).unwrap_or_default(),
            image: wants_native.then(|| native_image(&files)).flatten(),
            source: match &options.unsaved {
                Some(unsaved) => {
                    let unsaved = DiskSource::with_root(dunce::canonicalize(unsaved)?);
                    Arc::new(OverlaySource::new(vec![Box::new(unsaved), Box::new(DiskSource::with_root(project))])?)
                }
                None => Arc::new(DiskSource::with_root(project)),
            },
        }
    };
    #[cfg(not(feature = "scripting"))]
    let files = {
        let project = options.project.as_ref().ok_or("missing --project")?;
        let project = dunce::canonicalize(project)?;
        let scene = scene_in(&project, options.scene.as_ref().ok_or("missing --scene")?)?;
        Files { source: Arc::new(DiskSource::with_root(project)), scene, name: None }
    };
    #[cfg(all(feature = "nanite", feature = "scripting", not(target_os = "macos")))]
    if files.scripts.is_3d && options.draws() && !(options.has_window() && stock_player()) {
        horizon::prepare_3d();
    }
    #[cfg(feature = "scripting")]
    let repeat = match &options.repeat {
        Some((file, every, keep)) => Some(repeat::Repeat::open(file, *every, *keep)?),
        None => None,
    };
    #[cfg(feature = "scripting")]
    let kept = options.play_inputs.as_deref().map(kept_inputs::Kept::read).transpose()?;
    #[cfg(feature = "scripting")]
    let mut keeper = None;
    #[cfg(feature = "scripting")]
    let files = {
        let mut files = files;
        let of_a_test = options.scene_test.as_ref().map(|_| scene_test::SEED);
        let of_a_run = kept.as_ref().map(|kept| kept.head.seed);
        files.scripts.seed = repeat.as_ref().map(repeat::Repeat::seed).or(of_a_run).or(of_a_test);
        if let Some(path) = &options.keep_inputs {
            let seed = *files.scripts.seed.get_or_insert_with(hidl_std::math::any_seed);
            let from = options.from.clone().or_else(|| kept.as_ref()?.head.from.clone());
            let head = kept_inputs::Head { seed, scene: files.scene.clone(), from };
            // A game runs also where nothing can be written.
            match kept_inputs::Keeper::create(path, &head) {
                Ok(made) => keeper = Some(Rc::new(RefCell::new(made))),
                Err(why) => eprintln!("horizon-player: can't record the input: {}: {why}", path.display()),
            }
        }
        files
    };
    #[cfg(feature = "scripting")]
    let own = files.scripts.settings();
    #[cfg(feature = "scripting")]
    let is_published = files.scripts.published;
    #[cfg(feature = "scripting")]
    let interpreted = options.code.unwrap_or(own.code) == Code::Interpreted;
    #[cfg(feature = "scripting")]
    let files = Files { image: files.image.filter(|_| !interpreted), ..files };
    let mut read = Game::read(files)?;
    // Whoever works on the game wants to see the editor beside it.
    #[cfg(feature = "scripting")]
    {
        read.config.window.fullscreen &= !options.is_looked_into();
    }
    #[cfg(feature = "scripting")]
    {
        read.from = options.from.clone().or_else(|| kept.as_ref()?.head.from.clone());
        read.keeper = keeper;
        if let Some(mut kept) = kept {
            read.made_up = Some(Rc::new(RefCell::new(move |tick| kept.next(tick))));
        }
    }
    #[cfg(feature = "scripting")]
    if let Some(repeat) = &repeat {
        let mut player = repeat::Inputs::new(repeat.seed(), &read.actions, read.is_3d);
        read.made_up = Some(Rc::new(RefCell::new(move |_| Some(player.next()))));
        if let Some(host) = &read.scripts {
            repeat.begin(&mut host.borrow_mut());
        }
    }
    #[cfg(feature = "scripting")]
    let gameplay = read.scripts.clone();
    #[cfg(feature = "scripting")]
    let pushed = options.bridge.is_some().then(Rc::<RefCell<game::Pushed>>::default);
    #[cfg(feature = "scripting")]
    {
        read.pushed = pushed.clone();
    }
    #[cfg(feature = "scripting")]
    if let Some(host) = &gameplay {
        let mut host = host.borrow_mut();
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
        if interpreted {
            host.vm_mut().remove_native();
        }
        // Only an editor or a debugger can go back, so a game without one records nothing, unless someone asks for it here. A
        // published one says nothing about it in its project, so it has the usual values.
        let watched = if is_published { Settings::usual(Purpose::Run) } else { own.clone() };
        let history = options.history.unwrap_or(if options.is_looked_into() { watched.history } else { Duration::ZERO });
        if !history.is_zero() {
            host.record_time(history);
            host.limit_history(options.history_memory.unwrap_or((watched.history_memory as usize).saturating_mul(1 << 20)));
        }
        if options.is_looked_into() {
            host.allow_states(options.snapshots.unwrap_or(watched.snapshots));
            host.await_debugger(options.wait_for_debugger);
        } else if options.draws() || options.watch {
            // Nobody can go back to where a script failed, so the game goes on, also while somebody mends the script.
            host.go_on_after_faults();
        }
    }
    if options.headless_ticks.is_some() {
        read.config.max_catch_up = 1;
        read.config.max_delta = (1.0 / read.config.physics_hz as f32).next_up();
    }
    #[cfg(target_os = "windows")]
    if std::env::var("HORIZON_WINDOW").as_deref() == Ok("hidden") {
        read.config.window.visible = false;
    }
    let (title, scope, config) = (read.title.clone(), read.assets.clone(), read.config.clone());
    let dt = 1.0 / config.physics_hz as f32;
    let mut engine = GameEngine::new(config.clone());
    #[cfg(feature = "nanite")]
    if read.is_3d && options.draws() {
        use horizon::graphics_menu::quality::GraphicsWindow3D;
        // A film or a replay must not depend on the machine's saved preset.
        let menu = if options.has_window() {
            GraphicsWindow3D::for_game(&title).unwrap_or_else(|why| {
                eprintln!("Graphics settings will only apply for this session. {why}");
                GraphicsWindow3D::default()
            })
        } else {
            GraphicsWindow3D::default()
        };
        engine.set_graphics_window(Some(menu));
    }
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
    // Whoever works on the game reads the reason in it, and whoever plays it can send the log.
    if options.pack.is_none() || options.bridge.is_some() {
        engine.resources.insert(horizon::TellsReasons::OnTheScreen);
    } else if let Some(log) = &options.log {
        engine.resources.insert(horizon::TellsReasons::InTheLog(log.clone()));
    }
    #[cfg(feature = "nanite")]
    if options.draws() {
        engine.resources.insert(horizon::scene3d::StartWithRenderer3D::default());
        #[cfg(feature = "scripting")]
        game::take_loading_screen(&mut engine, &scope);
    }
    #[cfg(feature = "audio")]
    if options.has_window() {
        use horizon::sound::{AudioConfig, GameEngineAudioExt};
        engine.install_audio(AudioConfig::auto());
    }
    let link = match &options.bridge {
        Some(endpoint) => {
            // All ends of its pipe may be taken for a moment.
            let options = bridge::ConnectOptions { timeout: Duration::from_secs(2), ..bridge::ConnectOptions::default() };
            Some(bridge::spawn_io_pump(bridge::connect_with_retry(endpoint, options)?)?)
        }
        #[cfg(feature = "scripting")]
        None => own_debugger.or(saved_files),
        #[cfg(not(feature = "scripting"))]
        None => None,
    };
    if let Some(mut link) = link {
        // Who watches for saved files is a thread of the game itself.
        #[cfg(feature = "scripting")]
        let is_looked_into = options.is_looked_into();
        #[cfg(not(feature = "scripting"))]
        let is_looked_into = true;
        if is_looked_into {
            end_with_the_editor(link.clone());
        }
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
            word: bridge::editor_word(),
        }));
        if let Err(e) = hello {
            eprintln!("horizon-player: the editor left while the game loaded: {e}");
        }
        let mut local = LocalBridge::new(link).with_authoring();
        // A packed game has no files that somebody could edit.
        if options.project.is_some() {
            local = local.with_reload(|engine, path| {
                engine.file_changed(path);
                Ok(1)
            });
        }
        #[cfg(feature = "scripting")]
        let local = if let Some(host_rc) = gameplay.clone() {
            let lent = host_rc.clone();
            let local = local.with_registry(move |work| work(lent.borrow().registry()));
            let (scripts, root) = (host_rc.clone(), options.project.clone());
            let root = root.and_then(|root| Some(root.canonicalize().ok()?.to_str()?.trim_start_matches(r"\\?\").to_owned()));
            let drawn = host_rc.clone();
            let local = local
                .with_drawings(move |engine, on| drawn.borrow_mut().show_drawings(engine.scenes.world(), on));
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
                            let why = format!("no debugger connected within {limit} s. Starting without it");
                            eprintln!("horizon-player: {why}");
                            dap::warn(&why);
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
            let (saved, once) = (host_rc.clone(), options.watch);
            let local = local.with_news(move |engine| {
                let mut host = saved.borrow_mut();
                let mut news = reloaded(engine, &mut host, once);
                if !news.is_empty() {
                    engine.scenes.commands.jump_in_time();
                }
                if host.take_states_news() {
                    let mut state = states_json(&host);
                    // Not the answer to anything.
                    state["news"] = true.into();
                    news.push(BridgeMessage::TimeTravelState { ok: true, state, error: None });
                }
                news
            });
            local.with_time_travel(move |engine, op, args| {
                let viewport = engine.viewport();
                let dt = 1.0 / engine.config.physics_hz as f32;
                let world = engine.scenes.world_mut().ok_or("no active scene")?;
                let mut host = host_rc.borrow_mut();
                let reply = handle_time_travel(&mut host, world, dt, viewport, op, args);
                #[cfg(feature = "nanite")]
                if host.take_cut() {
                    engine.scenes.commands.jump_in_time();
                }
                engine.scenes.commands.request_frame();
                reply
            })
        } else {
            local
        };
        #[cfg(feature = "scripting")]
        let local = match pushed {
            Some(pushed) => {
                let mut driver = driver::Driver::new(gameplay.clone(), pushed);
                local.with_driver(move |engine, asked| driver.answer(engine, asked))
            }
            None => local,
        };
        engine.resources.insert(local);
    }
    let (game, progress) = read.begin(options.has_window() || options.no_window, options.has_window());
    Ok(Loaded {
        engine,
        game,
        scope,
        #[cfg(feature = "scripting")]
        gameplay,
        #[cfg(feature = "scripting")]
        repeat,
        progress,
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
        (None, Some(project)) => ScriptProject::scan(&DirFiles(dunce::canonicalize(project)?)),
        (None, None) => return Err("missing --project or --pack".into()),
    };
    if project.scripts.is_empty() {
        return Err("the game has no scripts".into());
    }
    // An image is only made for what is given away. Without a name such a game would have the folder of its saves together
    // with every other one that has none.
    let source = hidl_compiler::Module { path: "project.hor", source: &project.manifest };
    if let Ok(manifest) = hidl_compiler::packages::parse_manifest(source)
        && manifest.save_folder.is_none()
        && let Some(missing) = manifest.missing("name")
    {
        let line = 1 + project.manifest.get(..missing.start).unwrap_or_default().matches('\n').count();
        return Err(format!("{}:{line}: {} {}", missing.path, missing.code, missing.message).into());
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

/// Writes the file that a program can have beside it for its first start.
#[cfg(all(feature = "nanite", target_os = "windows"))]
fn emit_shaders(output: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use horizon::graphics::shader_store;
    shader_store::keep_in(horizon::desktop::PlatformPaths::cache("Horizon")?.join("shaders"));
    let shaders = shader_store::recent();
    if shaders.is_empty() {
        return Err("no recent DX12 shader cache of an engine program found".into());
    }
    std::fs::write(output, &shaders)?;
    println!("wrote shaders {} ({} bytes)", output.display(), shaders.len());
    Ok(())
}

/// What a run without a window says at its end. Standard output belongs to the debugger if there is one.
fn say(options: &Options, text: std::fmt::Arguments<'_>) {
    #[cfg(feature = "scripting")]
    if options.dap {
        eprintln!("{text}");
        return;
    }
    let _ = options;
    println!("{text}");
}

fn run(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(feature = "nanite", target_os = "windows"))]
    if let Some(output) = &options.emit_shaders {
        return emit_shaders(output);
    }
    #[cfg(feature = "scripting")]
    if let Some(output) = &options.emit_hni {
        return emit_hni(&options, output);
    }
    #[cfg(any(target_os = "macos", windows))]
    if options.has_window() && stock_player() {
        let window = horizon::EngineConfig::new("Horizon Player", 1280, 720).window;
        horizon::run_stock_player(window, move |extent, scale| {
            let Loaded {
                mut engine,
                game,
                progress,
                ..
            } = load(&options).map_err(|error| error.to_string())?;
            engine.resize(extent, scale);
            horizon::sound::activate_host(&mut engine);
            engine.start(game);
            progress.result.borrow().clone()?;
            // The window was there before anybody had read the project.
            if engine.config.window.fullscreen {
                engine.scenes.commands.set_fullscreen(true);
            }
            Ok(engine)
        })?;
        return Ok(());
    }
    #[cfg(any(windows, target_os = "linux"))]
    if options.has_window() && !options.is_a_test() && horizon::game_threads() > 1 {
        // An error doesn't go from one thread to another, its text does.
        let ended = horizon::on_game_thread(move |thread| play(&options, thread).map_err(|error| error.to_string()))?;
        return Ok(ended?);
    }
    let Loaded {
        mut engine,
        game,
        scope,
        #[cfg(feature = "scripting")]
        gameplay,
        #[cfg(feature = "scripting")]
        mut repeat,
        progress,
        dt,
    } = load(&options)?;
    #[cfg(feature = "scripting")]
    if let Some((name, limit)) = &options.scene_test {
        let host = gameplay.as_ref().ok_or("the game has no scripts")?;
        host.borrow_mut().run_test(name)?;
        if !options.no_window {
            engine.start(game);
            progress.result.borrow().clone()?;
            return scene_test::run(&mut engine, host, *limit, options.dap);
        }
    }
    if options.no_window {
        engine.run_unseen(game)?;
        progress.result.borrow().clone()?;
        return Ok(());
    }
    if let Some(job) = &options.render {
        let rendered = engine.render(game, job)?;
        progress.result.borrow().clone()?;
        println!("{} frames written to {}", rendered.frames, job.folder.display());
        return Ok(());
    }
    if let Some(ticks) = options.headless_ticks {
        engine.start(game);
        progress.result.borrow().clone()?;
        #[cfg(feature = "nanite")]
        wait_for_models(&mut engine);
        let mut ran = 0;
        #[cfg(feature = "nanite")]
        let mut scene = engine.scenes.generation;
        // The last tick may be held too, and whoever holds it wants to see its end.
        while (ran < ticks || engine.scenes.is_held()) && !engine.exiting() {
            // Another scene may have ticks of another length.
            let step = (1.0 / engine.config.physics_hz as f32).next_up();
            engine.config.max_delta = step;
            let before = progress.ticks.get();
            engine.tick(step);
            // It stands still for a debugger, and the tick isn't over.
            if engine.scenes.is_held() {
                // One that stops in `on tick` counts already. The turn that ends it goes on with the next one, which there
                // isn't after the last.
                if progress.ticks.get() != before {
                    ran += 1;
                    #[cfg(feature = "scripting")]
                    if ran == ticks
                        && let Some(host) = &gameplay
                    {
                        host.borrow_mut().pause();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }
            ran = ticks.min(ran + 1);
            #[cfg(feature = "scripting")]
            if let (Some(repeat), Some(host), Some(world)) = (&mut repeat, &gameplay, engine.scenes.world_mut()) {
                repeat.note(&mut host.borrow_mut(), world)?;
            }
            #[cfg(feature = "nanite")]
            if std::mem::replace(&mut scene, engine.scenes.generation) != engine.scenes.generation {
                wait_for_models(&mut engine);
            }
        }
        let ended = engine.exiting();
        #[cfg(feature = "scripting")]
        if let Some(repeat) = repeat {
            repeat.finish()?;
        }
        let world = engine.scenes.world_mut().ok_or("the scene didn't start")?;
        let completed = progress.ticks.get();
        #[cfg(feature = "scripting")]
        let script_summary = gameplay
            .as_ref()
            .map(|h| format!(" ({} script instances)", h.borrow().instance_count()))
            .unwrap_or_default();
        #[cfg(feature = "scripting")]
        if let Some(host) = &gameplay {
            say(&options, format_args!("scripts: {}", host.borrow().tier()));
        }
        #[cfg(not(feature = "scripting"))]
        let script_summary = String::new();
        let count = world.iter().count();
        say(&options, format_args!("loaded {count} entities{script_summary} and ran {completed} headless ticks"));
        if completed != ticks && options.verify_replay.is_some() {
            return Err(
                format!("replay needs {ticks} initial ticks, completed {completed}").into(),
            );
        }
        if let Some(ticks) = options.verify_replay {
            replay(
                &options,
                world,
                scope,
                #[cfg(feature = "scripting")]
                gameplay.as_ref(),
                ticks,
                dt,
            )?;
        }
        if ended {
            engine.finish_scenes();
        }
        // Who runs a game without a window goes by the number it ends with. The fault itself was printed in its tick.
        #[cfg(feature = "scripting")]
        if gameplay.as_ref().is_some_and(|host| host.borrow().fault().is_some()) {
            return Err("the game stopped at a script error".into());
        }
    } else {
        engine.run(game)?;
        progress.result.borrow().clone()?;
    }
    Ok(())
}

/// The game in its window, with the game, the window and the renderer on a thread each.
#[cfg(any(windows, target_os = "linux"))]
fn play(options: &Options, thread: horizon::GameThread) -> Result<(), Box<dyn std::error::Error>> {
    // What is loaded beside the game has to stay until it ends.
    let loaded = load(options)?;
    thread.run(loaded.engine, loaded.game)?;
    loaded.progress.result.borrow().clone()?;
    Ok(())
}

/// A published game that somebody started by hand. Nobody reads there what it prints: its console closes with it, or
/// there is none. A test, a script and Hex read what it prints and get no window.
fn started_by_hand(options: &Options, unseen: bool) -> bool {
    use std::io::IsTerminal;
    if options.pack.is_none() || options.bridge.is_some() || !options.has_window() {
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
        said += ".\n\nReinstall or download the game again.";
    }
    if let Some(log) = log {
        said += &format!("\n\nThe output of the game is in {}", log.display());
    }
    said
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    horizon::graphics::cpu_vulkan::limit_vector_width();
    horizon::core::allow_many_open_files();
    // The loading screen has to be there in time, counted from here.
    horizon::core::diagnostics::StartupTrace::begin();
    #[cfg(windows)]
    let output::Output { log, unseen } = output::open();
    #[cfg(not(windows))]
    let (log, unseen): (Option<PathBuf>, bool) = (None, false);
    let log = log.as_deref();
    let mut by_hand = false;
    let result = match options() {
        Ok(Some(mut options)) => {
            by_hand = started_by_hand(&options, unseen);
            options.log = log.map(Into::into);
            // The fault itself was printed when it happened.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(options))) {
                Ok(result) => result,
                Err(fault) => {
                    if by_hand {
                        tell("The Game Stopped", "An error occurred in the game.", log);
                    }
                    #[cfg(feature = "scripting")]
                    dap::end(Some("the game stopped because of an error"));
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
                tell("Can't Start the Game", &format!("{} (game.hpak not found)", Pack::DAMAGED), log);
            }
            Err(format!("{error}\n{USAGE}").into())
        }
    };
    #[cfg(feature = "scripting")]
    dap::end(result.as_ref().err().map(ToString::to_string).as_deref());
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
                tell("Can't Start the Game", &error.to_string(), log);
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
            "The game files are damaged or incomplete (truncated index).",
            "Reinstall or download the game again.",
            "The output of the game is in Dash.log",
        ]);
        // Another fault doesn't get better with a new copy.
        assert_eq!(for_the_player("no graphics card was found", None), "No graphics card was found");
    }
}
