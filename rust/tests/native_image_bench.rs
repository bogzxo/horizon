//! Measures the sample games with their scripts on the bytecode VM and from a NativeAOT image,
//! and checks that both give the same states. Slow, and only worth reading in a release build:
//!
//! `cargo test --release --test native_image_bench -- --ignored --nocapture`
//!
//! `HORIZON_BENCH_SAMPLES` is the folder with the projects (Hex's samples when not set), and the
//! packs that are measured are left in `HORIZON_BENCH_PACKS` when that is set.
#![cfg(all(feature = "scripting", any(target_os = "windows", target_os = "macos", target_os = "linux")))]

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

use hidl_compiler::{
    Program,
    mir::{FnId, Type},
};
use hidl_runtime::{
    Closure, Handle, Value, Vm,
    vm::{NativeOutcome, NativeTier},
};
use horizon::{
    assets2d::{Assets2D, SceneAssets},
    content::ContentStore,
    gameplay::{
        DirFiles, GameplayHost, META, NativeBuild, Pack, ProjectFiles, ScriptProject, ScriptTier,
        TickInput, build_native_image, native_entry, native_image,
    },
    scene::World,
};
use sha2::{Digest, Sha256};

const DT: f32 = 1.0 / 60.0;
const TICKS: u32 = 600;
const BOOTS: usize = 25;
const RUNS: usize = 11;
const SAMPLES: [&str; 2] = ["rad_horizon_racer", "solstice_dungeon"];

/// What runs the scripts.
#[derive(Clone, Copy, PartialEq)]
enum Arm {
    /// The sources, compiled at boot in the Dev profile. What a game without an image does.
    Vm,
    /// The program of the image with its machine code taken out: what the Release bytecode is
    /// worth without it.
    Bytecode,
    Native,
}

const ARMS: [Arm; 3] = [Arm::Vm, Arm::Bytecode, Arm::Native];

/// Counts every call a compiled tier could be given and leaves it to the interpreter.
struct Counter {
    program: Arc<Program>,
    calls: Vec<AtomicU64>,
    /// Calls with an argument that is not of the declared type, which machine code hands back.
    mistyped: Vec<AtomicU64>,
}

impl Counter {
    fn install(vm: &mut Vm) -> Arc<Self> {
        let program = vm.shared_program().clone();
        let zeros = || program.bytecode().iter().map(|_| AtomicU64::new(0)).collect();
        let counter = Arc::new(Self { calls: zeros(), mistyped: zeros(), program: program.clone() });
        vm.remove_native();
        assert!(vm.install_native(counter.clone()));
        counter
    }
}

impl NativeTier for Counter {
    fn program(&self) -> &Program {
        &self.program
    }

    fn runs(&self, _: FnId) -> bool {
        true
    }

    fn call(&self, _: &mut Vm, id: FnId, args: &[Value], _: Option<Handle<Closure>>) -> NativeOutcome {
        self.calls[id.0 as usize].fetch_add(1, Relaxed);
        let params = &self.program.mir().functions[id].params;
        let fits = params.len() == args.len()
            && params.iter().zip(args).all(|(ty, value)| match ty {
                Type::Int => matches!(value, Value::Int(_)),
                Type::Bool => matches!(value, Value::Bool(_)),
                Type::F32 => matches!(value, Value::F32(_)),
                Type::F64 => matches!(value, Value::F64(_)),
                Type::Vec2 => matches!(value, Value::Vec2(_)),
                _ => true,
            });
        if !fits {
            self.mistyped[id.0 as usize].fetch_add(1, Relaxed);
        }
        NativeOutcome::Declined
    }
}

/// An `HZPAK001` archive as Hex publishes one.
fn write_pack(entries: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut offset = 12 + entries.keys().map(|name| 50 + name.len()).sum::<usize>() as u64;
    let mut out = b"HZPAK001".to_vec();
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (name, bytes) in entries {
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(&Sha256::digest(bytes));
        out.extend_from_slice(name.as_bytes());
        offset += bytes.len() as u64;
    }
    entries.values().for_each(|bytes| out.extend_from_slice(bytes));
    out
}

struct Packs {
    plain: PathBuf,
    native: PathBuf,
    build: NativeBuild,
    build_ms: f64,
}

fn write_packs(project: &Path, out: &Path, name: &str) -> Packs {
    let files = DirFiles(project.to_owned());
    let mut entries: BTreeMap<_, _> = files
        .list()
        .into_iter()
        .filter(|rel| !rel.starts_with('.') && !rel.starts_with(META))
        .map(|rel| (rel.clone(), files.read(&rel).unwrap()))
        .collect();
    let manifest = String::from_utf8(entries["project.hor"].clone()).unwrap();
    let scene = manifest.split("entry_scene: \"").nth(1).unwrap().split('"').next().unwrap();
    let mut cook = serde_json::json!({
        "format": "HZPAK001",
        "name": name,
        "entry_scene": scene,
        "script": { "generator": "bytecode" },
    });
    let entry = format!("{META}manifest.json");
    entries.insert(entry.clone(), serde_json::to_vec_pretty(&cook).unwrap());
    let plain = out.join(format!("{name}.vm.hpak"));
    fs::write(&plain, write_pack(&entries)).unwrap();

    let started = Instant::now();
    let build = build_native_image(&ScriptProject::scan(&files).scripts).unwrap();
    let build_ms = started.elapsed().as_secs_f64() * 1e3;
    cook["script"] = serde_json::json!({
        "generator": "aot-image",
        "arch": env::consts::ARCH,
        "hni_entry": native_entry(),
    });
    entries.insert(entry, serde_json::to_vec_pretty(&cook).unwrap());
    entries.insert(native_entry(), build.image.clone());
    let native = out.join(format!("{name}.aot.hpak"));
    fs::write(&native, write_pack(&entries)).unwrap();
    Packs { plain, native, build, build_ms }
}

/// A game whose scripts are loaded and whose scene is not.
struct Loaded {
    host: GameplayHost,
    assets: SceneAssets,
    scene: String,
    /// Making the host: compiling the scripts, or reading and mapping the image.
    scripts_ms: f64,
}

struct Game {
    host: GameplayHost,
    world: World,
    scripts_ms: f64,
    /// From opening the pack to the end of the first tick.
    boot_ms: f64,
}

fn load(packs: &Packs, arm: Arm) -> Loaded {
    let pack = Pack::open(if arm == Arm::Vm { &packs.plain } else { &packs.native }).unwrap();
    let scene = pack.entry_scene().unwrap();
    let ScriptProject { scripts, prefabs, .. } = ScriptProject::scan(&pack);
    let assets = Assets2D::new(Arc::new(ContentStore::new(pack.source().content())));
    let assets = SceneAssets::new(&assets, &scene);
    let started = Instant::now();
    let scope = Some(assets.clone());
    let mut host = match native_image(&pack) {
        Some(image) => GameplayHost::with_native_image(scripts, scope, prefabs, &image),
        None => GameplayHost::new(scripts, scope, prefabs),
    }
    .unwrap();
    let scripts_ms = started.elapsed().as_secs_f64() * 1e3;
    match arm {
        Arm::Vm => assert_eq!(*host.tier(), ScriptTier::Vm),
        _ => assert!(matches!(host.tier(), ScriptTier::Native { .. }), "{}", host.tier()),
    }
    if arm != Arm::Native {
        host.vm_mut().remove_native();
    }
    Loaded { host, assets, scene, scripts_ms }
}

fn stage(game: &Loaded) -> World {
    let mut world = World::new();
    world.resources.insert(game.assets.clone());
    let scene = game.assets.scene_spec(&game.scene).unwrap();
    let report = scene.apply_with(&mut world, game.host.registry(), Some(&game.assets));
    assert!(report.is_clean(), "{report:?}");
    world.initialize_all();
    world
}

fn boot(packs: &Packs, arm: Arm) -> Game {
    let started = Instant::now();
    let mut game = load(packs, arm);
    let mut world = stage(&game);
    game.host.step(&mut world, DT, &input(0)).unwrap_or_else(|f| panic!("{f}"));
    let boot_ms = started.elapsed().as_secs_f64() * 1e3;
    Game { host: game.host, world, scripts_ms: game.scripts_ms, boot_ms }
}

/// Somebody playing: the same presses for every arm, the actions of both games at once.
fn input(tick: u32) -> TickInput {
    let hold = |every: u32, length: u32| tick % every < length;
    let pressed = |every: u32| tick % every == 0;
    let sway = (tick as f32 * 0.05).sin();
    TickInput::default()
        .with("steer", sway, sway != 0.0, false)
        .with("throttle", 1.0, hold(200, 170), pressed(200))
        .with("brake", 1.0, hold(200, 190) && !hold(200, 180), tick % 200 == 180)
        .with("turbo", 1.0, hold(150, 60), pressed(150))
        .with("sunset_toggle", 0.0, tick % 240 == 120, tick % 240 == 120)
        .with("move_x", sway, sway != 0.0, false)
        .with("move_y", (tick as f32 * 0.031).cos(), true, false)
        .with("attack", 0.0, hold(45, 5), pressed(45))
        .with("dash", 0.0, hold(130, 4), pressed(130))
        .with("interact", 0.0, hold(60, 3), pressed(60))
        .with("render_toggle", 0.0, tick % 300 == 150, tick % 300 == 150)
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// The median and, in brackets, the quickest and the slowest tenth.
fn spread(mut values: Vec<f64>) -> (f64, String) {
    let middle = median(&mut values);
    let (low, high) = (values[values.len() / 10], values[values.len() - 1 - values.len() / 10]);
    (middle, format!("{middle:.3} ({low:.3} to {high:.3})"))
}

/// A game that is nearly all arithmetic in functions with typed parameters, the best case for
/// machine code. When the samples gain nothing, this says whether the image works at all.
fn write_control(root: &Path) {
    let file = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    file("project.hor", "project {\n    name: \"Control\",\n    namespace: Control,\n    version: 0.1.0,\n    typing: loose,\n    entry_scene: \"scenes/Main.scene.hor\",\n}\n");
    file("scenes/Main.scene.hor", "scene 2d\nentity Mixer {\n  Mixer mixer {},\n}\n");
    file(
        "scripts/Mixer.hor",
        r#"func mix(seed: int, steps: int): int {
    var x = seed;
    for (i in 0..steps) {
        x = (x * 31 + i * 17) % 100003;
    }
    x
}

behaviour Mixer() {
    var sum: int = 1;
    on fixed_tick(dt) {
        this.sum = mix(this.sum, 5000);
    }
}
"#,
    );
}

#[test]
#[ignore = "a benchmark"]
fn sample_games_with_and_without_native_code() {
    let samples = env::var_os("HORIZON_BENCH_SAMPLES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hex/samples"),
        PathBuf::from,
    );
    let kept = env::var_os("HORIZON_BENCH_PACKS").map(PathBuf::from);
    let out = kept.clone().unwrap_or_else(|| {
        env::temp_dir().join(format!("horizon-native-bench-{}", std::process::id()))
    });
    fs::create_dir_all(&out).unwrap();
    for name in SAMPLES {
        let packs = write_packs(&samples.join(name), &out, name);
        measure(name, &packs);
    }
    let control = out.join("control");
    write_control(&control);
    let packs = write_packs(&control, &out, "control");
    fs::remove_dir_all(&control).unwrap();
    measure("control", &packs);
    if kept.is_none() {
        fs::remove_dir_all(&out).unwrap();
    }
}

fn measure(name: &str, packs: &Packs) {
    println!("\n## {name}\n");
    let size = |path: &Path| fs::metadata(path).unwrap().len();
    let (plain, native) = (size(&packs.plain), size(&packs.native));
    println!(
        "size: pack without image {plain} B, with image {native} B, difference {} B, image {} B; build {:.1} ms",
        native - plain,
        packs.build.image.len(),
        packs.build_ms
    );

    // The same states on every tick, first, so nothing below measures different games. All play in
    // one world, one after the other, because a snapshot has the number of its world in it.
    let mut world = None;
    let mut expected: Vec<(usize, String)> = Vec::new();
    for arm in ARMS {
        let mut game = load(packs, arm);
        let (world, start) = world.get_or_insert_with(|| {
            let world = stage(&game);
            let start = world.snapshot(game.host.codecs()).unwrap();
            (world, start)
        });
        world.restore(start, game.host.codecs()).unwrap();
        for tick in 0..TICKS as usize {
            game.host.step(world, DT, &input(tick as u32)).unwrap_or_else(|f| panic!("{f}"));
            assert!(game.host.fault().is_none());
            let state = game.host.state_digest(world).unwrap();
            let state = (state.len(), format!("{:x}", Sha256::digest(&state)));
            match expected.get(tick) {
                None => expected.push(state),
                Some(vm) => assert!(state == *vm, "tick {tick} differs from the VM"),
            }
        }
    }
    let (length, digest) = expected.last().unwrap();
    println!(
        "states: identical after each of {TICKS} ticks, 0 faults; last {length} B, sha256 {digest}"
    );

    // Boot and 600 ticks, taking turns so a slow moment of the machine is everyone's
    let mut scripts = [const { Vec::new() }; 3];
    let mut boots = [const { Vec::new() }; 3];
    let mut ticks = [const { Vec::new() }; 3];
    for run in 0..BOOTS {
        for turn in 0..ARMS.len() {
            let arm = (run + turn) % ARMS.len();
            let mut game = boot(packs, ARMS[arm]);
            scripts[arm].push(game.scripts_ms);
            boots[arm].push(game.boot_ms);
            if run < RUNS {
                let inputs: Vec<_> = (0..TICKS).map(input).collect();
                let started = Instant::now();
                for input in &inputs {
                    game.host.step(&mut game.world, DT, input).unwrap_or_else(|f| panic!("{f}"));
                }
                ticks[arm].push(started.elapsed().as_secs_f64() * 1e3);
            }
        }
    }
    for (what, times) in [
        ("script load ms", scripts),
        ("pack to first tick ms", boots),
        ("600 ticks ms", ticks),
    ] {
        let [vm, bytecode, native] = times.map(spread);
        println!(
            "{what}: VM {} | image, no machine code {} | NativeAOT {} | {:.3}x",
            vm.1,
            bytecode.1,
            native.1,
            vm.0 / native.0
        );
        if what.starts_with("600") {
            let per_tick = |ms: f64| ms * 1e3 / f64::from(TICKS);
            println!(
                "us/tick: VM {:.2} | image, no machine code {:.2} | NativeAOT {:.2}",
                per_tick(vm.0),
                per_tick(bytecode.0),
                per_tick(native.0)
            );
        }
    }

    // Which functions those ticks call, and which of them are machine code
    let mut game = boot(packs, Arm::Native);
    let counter = Counter::install(game.host.vm_mut());
    for tick in 0..TICKS {
        game.host.step(&mut game.world, DT, &input(tick)).unwrap_or_else(|f| panic!("{f}"));
    }
    let count = |calls: &[AtomicU64], id: usize| calls[id].load(Relaxed);
    let of = |native: bool| {
        packs
            .build
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| f.fallback.is_none() == native)
            .map(|(id, _)| (count(&counter.calls, id), count(&counter.mistyped, id)))
            .fold((0, 0), |sum, (calls, mistyped)| (sum.0 + calls, sum.1 + mistyped))
    };
    let ((hits, handed_back), (vm, _)) = (of(true), of(false));
    println!(
        "functions: {} of {} native; calls in {TICKS} ticks: {} to machine code ({handed_back} mistyped), {vm} to the VM, {:.1}% native",
        packs.build.native_count(),
        packs.build.functions.len(),
        hits - handed_back,
        (hits - handed_back) as f64 * 100.0 / (hits + vm).max(1) as f64
    );
    let mut order: Vec<usize> = (0..packs.build.functions.len()).collect();
    order.sort_by_key(|&id| std::cmp::Reverse(count(&counter.calls, id)));
    for id in order {
        let function = &packs.build.functions[id];
        let calls = count(&counter.calls, id);
        if calls > 0 || function.fallback.is_none() {
            println!(
                "| {} | `{}` | {calls} | {} |",
                function.path,
                function.name,
                function.fallback.as_deref().unwrap_or("native")
            );
        }
    }
}
