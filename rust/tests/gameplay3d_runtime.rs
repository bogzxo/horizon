//! Scripts of a 3D project on the host: every name that HIDL's table of the 3D world promises, layers by name,
//! queries, contacts, and the default character controller on the VM, on the JIT and from a NativeAOT image.
#![cfg(all(feature = "scripting", feature = "nanite"))]

use std::{collections::BTreeMap, fmt::Write as _, fs, io, path::Path, sync::Arc};

use hidl_compiler::gameplay::schema::{self, Component, D2, D3, Member, MemberKind};
use horizon::{
    assets2d::{Assets2D, PropertyKind, Registry, SceneAssets, SceneSpec, SpawnReport},
    components2d::SceneLight2D,
    assets3d::AssetPath,
    components3d::{
        Animator3D, Camera3D, Collider3D, GroundMasks3D, GroundPaint, GroundPart3D, OmniLight3D, ParticleEmitter3D, Poses, Ragdoll3D, RigidBody3D, Environment3D, EnvironmentPresets3D, provide_collision,
        ClipEvent3D, provide_events, provide_rig,
    },
    content::{ContentStore, MemorySource},
    gameplay::{GameplayHost, Preset3D, ProjectFiles, ScriptProject, ScriptSource, ScriptTier, SoundRequest, TickInput, set_scene_gravity},
    glam::{Affine3A, Vec2, Vec3},
    render3d::nanite::{
        CollisionMesh,
        mesh3d::rig::{Bone, Clip, Joint, Placement, Rig},
    },
    hidl::Value,
    nature::{Ground, Weather, WeatherNow},
    physics3d::Physics3D,
    render3d::DebugView,
    scene::{EntityId, World, WorldSnapshot},
};

#[path = "gameplay3d_runtime/breaking.rs"]
mod breaking;
#[path = "gameplay3d_runtime/cells.rs"]
mod cells;
#[path = "gameplay3d_runtime/cutscenes.rs"]
mod cutscenes;
#[path = "gameplay3d_runtime/look_files.rs"]
mod look_files;

const DT: f32 = 1.0 / 60.0;
const MANIFEST: &str = "project { name: \"Test\", namespace: Test, version: 0.1.0, typing: loose, layers: [world, actors, camera_blockers], tags: [player, crate] }";

/// A project in memory.
#[derive(Clone, Default)]
struct Files(BTreeMap<String, Vec<u8>>);

impl Files {
    fn new(files: &[(&str, &str)]) -> Self {
        let files = files.iter().map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()));
        Self([("project.hor".to_owned(), MANIFEST.as_bytes().to_vec())].into_iter().chain(files).collect())
    }

    /// A scene with one behaviour script in it.
    fn scene(script: &str, scene: &str) -> Self {
        Self::new(&[("scripts/Probe.hor", script), ("scenes/Main.scene.hor", &format!("scene 3d\n{scene}"))])
    }

    fn from_disk(root: &Path) -> Self {
        fn walk(root: &Path, directory: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, into);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
                    into.insert(name, fs::read(&path).unwrap());
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(root, root, &mut files);
        Self(files)
    }

    fn course() -> Self {
        Self::from_disk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/gameplay3d_fixture"))
    }

    fn project(&self) -> ScriptProject {
        ScriptProject::scan(self)
    }

    fn assets(&self, scene: &str) -> SceneAssets {
        let source = MemorySource::from_entries(self.0.clone()).unwrap();
        SceneAssets::new(&Assets2D::new(Arc::new(ContentStore::new(Arc::new(source)))), scene)
    }
}

impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.get(path).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path))
    }
}

struct Game {
    host: GameplayHost,
    world: World,
}

fn boot(files: &Files, scene: &str, make: impl FnOnce(ScriptProject, Option<SceneAssets>) -> GameplayHost) -> Game {
    let assets = files.assets(scene);
    let host = make(files.project(), Some(assets.clone()));
    let world = filled(&host, &assets, scene);
    Game { host, world }
}

fn filled(host: &GameplayHost, assets: &SceneAssets, scene: &str) -> World {
    let spec = assets.scene_spec(scene).unwrap();
    let mut world = World::new();
    world.resources.insert(assets.clone());
    let report = spec.apply_with(&mut world, host.registry(), Some(assets));
    assert!(report.is_clean(), "{report:?}");
    set_scene_gravity(&mut world, &spec);
    world.initialize_all();
    world
}

fn on_the_vm(project: ScriptProject, assets: Option<SceneAssets>) -> GameplayHost {
    let mut host = GameplayHost::for_project(project, assets).unwrap();
    host.vm_mut().remove_native();
    host
}

impl Game {
    /// The scene of [`Files::scene`].
    fn new(script: &str, scene: &str) -> Self {
        boot(&Files::scene(script, scene), "scenes/Main.scene.hor", on_the_vm)
    }

    /// Goes to another scene, as the player does for `change_scene`.
    fn go(&mut self, files: &Files, scene: &str) {
        let assets = files.assets(scene);
        assert!(self.host.leave_scene(&mut self.world));
        self.host.begin_scene(Some(assets.clone())).unwrap();
        self.world = filled(&self.host, &assets, scene);
    }

    fn step(&mut self) {
        self.step_with(&TickInput::default());
    }

    fn step_with(&mut self, input: &TickInput) {
        self.host.step(&mut self.world, DT, input).unwrap_or_else(|fault| panic!("{fault}"));
    }

    fn entity(&self, name: &str) -> EntityId {
        self.world.find(name).unwrap_or_else(|| panic!("no entity {name}"))
    }

    fn at(&self, name: &str) -> Vec3 {
        self.world.world_matrix(self.entity(name)).unwrap().translation.into()
    }

    /// A field of the behaviour that is called `probe` on `entity`.
    fn field(&self, entity: &str, field: &str) -> Value {
        self.host.script_field(self.entity(entity), "probe", field).unwrap_or_else(|| panic!("no field {field}"))
    }

    fn text(&self, field: &str) -> String {
        match self.field("Probe", field) {
            Value::String(text) => text,
            other => panic!("{field} is {other:?}"),
        }
    }

    fn number(&self, field: &str) -> f64 {
        self.field("Probe", field).as_f64().unwrap_or_else(|| panic!("{field} is no number"))
    }

    /// Everything a tick can change, without the line counters, which a rewind does not turn back.
    fn state(&self) -> String {
        let digest = self.host.state_digest(&self.world).unwrap();
        let text = String::from_utf8_lossy(&digest);
        let counters = ["line horizon.hor:", "line scripts/"].iter().filter_map(|start| text.find(start)).min();
        text[..counters.unwrap_or(text.len())].to_owned()
    }
}

#[test]
fn a_script_sees_the_camera_at_the_end_of_its_arm() {
    let script = r#"behaviour Probe {
    var seen: vec3 = vec3(0.0, 0.0, 0.0);
    var move: bool = false;
    on fixed_tick(dt) {
        this.seen = nodes.Eye.world_position;
        if (this.move) nodes.Eye.world_position = this.seen + vec3(0.0, 1.0, 0.0);
        this.move = false;
    }
}
"#;
    let scene = "entity Probe { position: (0, 2, 0), Probe probe {},
        entity Arm { SpringArm3D arm { length: 4, radius: 0.1 }, entity Eye { Camera3D camera {} } } }
      entity Back { position: (0, 2, 3), PrototypeBlock3D wall { size: (4, 4, 0.2) } }";
    let mut game = Game::new(script, scene);
    let seen = |game: &Game| match game.field("Probe", "seen") {
        Value::Vector(v) => Vec3::from_slice(&v),
        other => panic!("{other:?}"),
    };
    (0..3).for_each(|_| game.step());
    // The wall is in the way, and the sphere at the end stops in front of it.
    assert!(seen(&game).abs_diff_eq(Vec3::new(0.0, 2.0, 2.8), 0.02), "{}", seen(&game));
    let wall = game.entity("Back");
    game.world.destroy(wall);
    (0..120).for_each(|_| game.step());
    assert!(seen(&game).abs_diff_eq(Vec3::new(0.0, 2.0, 4.0), 0.02), "{}", seen(&game));
    // Where a script puts it is where it is then, and not another arm further away.
    let probe = game.entity("Probe");
    game.host.set_script_field(probe, "probe", "move", &Value::Bool(true)).unwrap();
    (0..3).for_each(|_| game.step());
    assert!(seen(&game).abs_diff_eq(Vec3::new(0.0, 3.0, 4.0), 0.02), "{}", seen(&game));
}

// ---- the table of names ---------------------------------------------------------------------

/// An argument for a parameter of the table.
fn argument(name: &str, ty: &str, values: &[&str]) -> String {
    match (ty, values) {
        ("choice", [first, ..]) => (*first).into(),
        ("field" | "dynamic", _) => "me.position".into(),
        ("duration", _) => "100ms".into(),
        ("color", _) => "0xff4040".into(),
        ("asset", _) if name == "preset" => "environments.cave".into(),
        ("asset", _) if name == "garment" => "garments.jacket".into(),
        ("asset", _) => "\"assets/tone.wav\"".into(),
        ("int", _) => "2".into(),
        ("text?", _) => "\"G\"".into(),
        ("vec3", _) if name == "at" || name == "from" => "vec3(0.0, 3.0, 0.0)".into(),
        ("place", _) => "scene.Floor".into(),
        ("vec3", _) => "vec3(0.0, -1.0, 0.0)".into(),
        ("vec2", _) => "vec2(0.0, 0.0)".into(),
        ("quat", _) => "quat.axis_angle(vec3(0.0, 1.0, 0.0), 90deg)".into(),
        // It has two ways, so that each of them can get another key.
        ("action", _) => "move_x".into(),
        ("text", _) => "\"look_x\"".into(),
        ("float", _) if name == "distance" => "9.0".into(),
        ("float", _) => "0.5".into(),
        ("bool", _) => "true".into(),
        ("layers", _) => "world".into(),
        // A component of the scene, such as the path to follow.
        (part, _) if D3.component(part).is_some() => format!("scene.Has{part}.part"),
        ("tag", _) => "player".into(),
        ("component", _) => "Mark".into(),
        ("angle", _) => "30deg".into(),
        other => panic!("what is a {other:?}"),
    }
}

/// The components of the table that this engine has. `the_table_and_the_registry_have_the_same_components` names those that it
/// lacks, and one of them must not keep the others from being tried.
fn components_here() -> Vec<&'static Component> {
    let registry = Registry::standard();
    D3.components.iter().filter(|component| registry.is_registered(component.name)).collect()
}

/// The same for a scene with every component and a script that calls every function.
fn without_what_is_missing(mut scene: String, mut calls: String) -> (String, String) {
    let here = components_here();
    let lines = |text: &str, not: &str| text.split_inclusive('\n').filter(|line| !line.contains(not)).collect::<String>();
    for name in D3.components.iter().map(|component| component.name).filter(|name| here.iter().all(|here| here.name != *name)) {
        let part = name.to_lowercase();
        scene = lines(&scene, &format!(" {name} {part} "));
        calls = calls.replace(&format!("{part}: {name}, "), "").replace(&format!(", {part}: {name} "), " ");
        calls = lines(&calls, &format!(" me.{part}."));
    }
    (scene, calls)
}

/// Lines that read every member of `on`, write what can be written, and call every method. What is not there is
/// added to `missing`.
fn use_members(out: &mut String, on: &str, members: &[Member], shape: &str) {
    for member in members {
        let name = member.name;
        // The table of 2D has it, and no entity does. One cutscene plays at a time, so `play` can't be called in a row and
        // has tests of its own.
        if matches!((on, name), ("me", "layer") | ("cutscene", "play")) {
            continue;
        }
        match member.kind {
            MemberKind::Event => {}
            MemberKind::Field => {
                // A type with a `?` may well say that there is nothing.
                if member.ty.ends_with('?') {
                    let _ = writeln!(out, "  {{ let got = {on}.{name}; }}");
                } else {
                    let _ = writeln!(out, "  if ({on}.{name} == null) missing = missing + \"{shape}.{name} \";");
                }
                if member.writable {
                    let _ = writeln!(out, "  {{ let value = {on}.{name}; {on}.{name} = value; }}");
                    for value in member.values {
                        let _ = writeln!(out, "  {on}.{name} = {value};");
                    }
                }
                // The list's elements are read by the WearEffect3D entry of the shape table.
                if member.ty != "list<WearEffect3D>" {
                    use_members(out, &format!("{on}.{name}"), member.members, member.ty);
                }
            }
            MemberKind::Method => call(out, &format!("{on}.{name}"), member, shape),
        }
    }
}

/// Lines that call a function in every way the table allows.
fn call(out: &mut String, callee: &str, member: &Member, shape: &str) {
    let given = |count: usize, is_named: bool| {
        // The field of a tween stands first, and the rest has names.
        let of_a_field = member.params.first().is_some_and(|first| first.ty == "field");
        let params = member.params[..count].iter().enumerate().map(|(at, p)| {
            let value = argument(p.name, p.ty, p.values);
            if is_named && p.optional || of_a_field && at > 0 { format!("{}: {value}", p.name) } else { value }
        });
        params.collect::<Vec<_>>().join(", ")
    };
    // With and without what may be left out, which has a name or stands in its place.
    let (needed, all) = (member.params.iter().filter(|p| !p.optional).count(), member.params.len());
    let mut calls = vec![given(needed, false), given(all, false), given(all, true)];
    calls.dedup();
    for value in member.params.first().map_or(&[][..], |p| p.values).iter().filter(|_| needed == 1) {
        calls.push(format!("\"{value}\""));
    }
    for arguments in calls {
        let call = format!("{callee}({arguments})");
        let line = match member.ty {
            "void" => format!("  {call};"),
            // What isn't there is a fault here too. There may be nothing to give, and a task can't be compared.
            ty if ty.ends_with('?') || ty.starts_with("Task") => format!("  {{ let got = {call}; }}"),
            _ => format!("  if ({call} == null) missing = missing + \"{shape}.{}() \";", member.name),
        };
        let _ = writeln!(out, "{line}");
    }
}

/// What a script that waits in `input.next_button()` goes on with in the next tick.
fn a_button() -> TickInput {
    TickInput { button: Some("E".into()), ..TickInput::default() }
}

/// The preset that a script goes over to which calls everything.
const CAVE: &str = "environment Cave { fog: { density: 0.1 } }\n";
const JACKET: &str = "let garment = { slot: \"outer\", model: \"clothes/jacket.glb\" };\n";

/// A script that uses the whole table, and a scene with every component for it.
fn whole_table() -> Files {
    let mut body = String::new();
    for root in D3.roots {
        use_members(&mut body, root.name, root.members, root.name);
    }
    for function in D3.functions {
        call(&mut body, function.name, function, "game");
    }
    for shape in D3.shapes {
        let on = match shape.name {
            "Entity" => "nodes.Child",
            "Transform3D" => "me.transform",
            "Pose3D" => "me.pose",
            "Hit3D" => "hit",
            "Ray3D" => "ray",
            "WearEffect3D" => "scene.HasMaterial3D.part.wear.effects[0]",
            // Only `on_contact`, `on_water` and `on_break` get one, and it takes water or a mask that was read. All have tests of their own.
            "Contact3D" | "GroundUnder" | "Impact3D" | "WaterAt" | "WaterTouch3D" => continue,
            other => panic!("what is a {other}"),
        };
        use_members(&mut body, on, shape.members, shape.name);
    }
    let mut scene = String::from("entity Floor { layer: world, PrototypeBlock3D block { size: (40, 0.2, 40) } }\n");
    let _ = writeln!(scene, "entity Probe {{ position: (0, 6, 0), tags: [player], Probe probe {{}}, entity Child {{ tags: [crate] }} }}");
    for component in components_here() {
        let name = component.name;
        let fields = if name == "Material3D" { "wear: { effects: [{ effect: scuffs, amount: 0.37 }] }" } else { "" };
        let _ = writeln!(scene, "entity Has{name} {{ position: (0, 9, 0), tags: [crate], {name} part {{ {fields} }} }}");
        use_members(&mut body, &format!("scene.Has{name}.part"), component.members, name);
    }
    body.push_str("  if (scene.HasMaterial3D.part.wear.effects[0].effect != \"scuffs\") missing = missing + \"WearEffect3D.effect value \";\n");
    let script = format!(
        r#"component Mark {{ }}
behaviour Probe {{
    var missing: text = "not run";
    var names: text = "";
    on fixed_tick(dt) {{
        this.missing = use_everything(me, nodes);
        this.names = layers.camera_blockers + tags.crate + actions.look_x + prefabs.thing;
    }}
}}
"#
    );
    // One function may only use the names of its own scope, so everything stays in the hook.
    let script = script.replace(
        "        this.missing = use_everything(me, nodes);\n",
        &format!(
            "  var missing = \"\";\n  let hit = physics3d.raycast(vec3(0.0, 3.0, 0.0), vec3(0.0, -1.0, 0.0), 9.0, \"world\");\n  let ray = scene.HasCamera3D.part.screen_to_ray(vec2(0.0, 0.0));\n{body}  this.missing = missing;\n"
        ),
    );
    let mut files = Files::scene(&script, &scene);
    files.0.insert("prefabs/thing.prefab.hor".into(), b"prefab 3d\nentity Thing {}".to_vec());
    files.0.insert("environments/cave.environment.hor".into(), CAVE.into());
    files.0.insert("clothes/jacket.garment.hor".into(), JACKET.into());
    files.0.insert("assets/tone.wav".into(), tone());
    files
}

/// A short sound without anything to hear.
fn tone() -> Vec<u8> {
    let samples = [0; 200];
    let mut out = b"RIFF".to_vec();
    out.extend((36 + samples.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16, 1].map(u16::to_le_bytes).concat());
    out.extend([48_000u32, 96_000].map(u32::to_le_bytes).concat());
    out.extend([2u16, 16].map(u16::to_le_bytes).concat());
    out.extend(b"data");
    out.extend((samples.len() as u32).to_le_bytes());
    out.extend(samples);
    out
}

/// The same for a 2D project: everything that stands in the scope of a script, every function and every method of a
/// component. The fields of the components have a test of their own.
#[test]
fn host_binds_every_schema_entry_of_2d() {
    let mut body = String::new();
    for root in D2.roots {
        use_members(&mut body, root.name, root.members, root.name);
    }
    for function in D2.functions {
        call(&mut body, function.name, function, "game");
    }
    for shape in D2.shapes {
        let on = match shape.name {
            "Entity" => "nodes.Child",
            "Pose" => "me.pose",
            "Hit2D" => "hit",
            // Only `on_hit` gets one.
            "HitInfo2D" => continue,
            other => panic!("what is a {other}"),
        };
        use_members(&mut body, on, shape.members, shape.name);
    }
    let mut scene = String::from(
        "entity Floor { position: (0, -20), layer: world, RigidBody2D body { kind: static }, Collider2D box { size: (400, 8) } }
        entity Probe { tags: [player], Probe probe {}, entity Child {} }\n",
    );
    for component in D2.components.iter().filter(|c| c.name != "Transform2D") {
        let name = component.name;
        let methods = component.members.iter().filter(|m| m.kind == MemberKind::Method);
        let on = format!("scene.Has{name}.part");
        methods.for_each(|method| call(&mut body, &format!("{on}.{}", method.name), method, name));
        // A map is the only one that needs a file.
        let given = if name == "Tilemap2D" { "asset: \"maps/small.tmx\"" } else { "" };
        let _ = writeln!(scene, "entity Has{name} {{ position: (900, 0), {name} part {{ {given} }} }}");
    }
    let script = format!(
        "component Mark {{ }}
        behaviour Probe {{ var missing: text = \"not run\"; on fixed_tick(dt) {{
        var missing = \"\";
        let hit = physics2d.raycast(vec2(0.0, 0.0), vec2(0.0, -1.0), 50.0);
        if (hit == null) {{ this.missing = \"the floor\"; return; }}
        {body} this.missing = missing; }} }}"
    );
    let map = r#"<map version="1.0" orientation="orthogonal" width="1" height="1" tilewidth="8" tileheight="8"></map>"#;
    let scene = format!("scene 2d\n{scene}");
    let mut files = Files::new(&[("scripts/Probe.hor", &script), ("scenes/Main.scene.hor", &scene), ("maps/small.tmx", map)]);
    files.0.insert("assets/tone.wav".into(), tone());
    let mut games = vec![boot(&files, "scenes/Main.scene.hor", on_the_vm)];
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    games.push(boot_compiled(&files));
    for mut game in games {
        // The physics doesn't know the floor before the first step.
        game.world.fixed_update(DT);
        game.step();
        for _ in 0..3 {
            game.step_with(&a_button());
            let said = game.host.take_output();
            assert_eq!((game.text("missing").as_str(), said.as_str()), ("", ""), "{}", game.host.tier());
        }
    }
}

/// The game on machine code, as it is published.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn boot_compiled(files: &Files) -> Game {
    let build = horizon::gameplay::build_native_image_for(&files.project()).unwrap();
    let from_image = |project, assets| GameplayHost::for_project_with_image(project, assets, &build.image).unwrap();
    let game = boot(files, "scenes/Main.scene.hor", from_image);
    assert!(matches!(game.host.tier(), ScriptTier::Native { .. }), "{}", game.host.tier());
    game
}

fn script_engines(files: &Files) -> Vec<(&'static str, Game)> {
    let scene = "scenes/Main.scene.hor";
    let mut games = vec![("VM", boot(files, scene, on_the_vm))];
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        let developed = |project, assets| {
            let mut host = GameplayHost::for_project(project, assets).unwrap();
            assert!(host.vm_mut().await_native(std::time::Duration::from_secs(60)));
            host
        };
        games.push(("Cranelift", boot(files, scene, developed)));
        games.push(("NativeAOT", boot_compiled(files)));
    }
    games
}

#[test]
fn host_binds_every_schema_entry() {
    let files = whole_table();
    let project = files.project();
    assert!(project.is_3d);
    // What the compiler resolves a project with is what the host installs.
    assert_eq!(schema::host_names(true), schema::NAMES_3D);
    let mut games = vec![boot(&files, "scenes/Main.scene.hor", on_the_vm)];
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    games.push(boot_compiled(&files));
    for mut game in games {
        game.step();
        for _ in 0..3 {
            game.step_with(&a_button());
            let said = game.host.take_output();
            assert_eq!((game.text("missing").as_str(), said.as_str()), ("", ""), "{}", game.host.tier());
        }
        assert_eq!(game.text("names"), "camera_blockerscratelook_xprefabs/thing.prefab.hor");
    }
}

#[test]
fn the_game_reads_and_changes_character_soft_motion() {
    let script = r#"behaviour Probe {
        var initial: bool = false;
        var changed: bool = false;
        on ready {
            this.initial = pipeline3d.soft_motion;
            pipeline3d.soft_motion = !this.initial;
        }
        on fixed_tick(dt) { this.changed = pipeline3d.soft_motion; }
    }"#;
    for expected in [true, false] {
        let mut files = Files::scene(script, "entity Probe { Probe probe {} }");
        if !expected {
            let manifest = format!("{}, soft_motion: false }}", MANIFEST.trim_end_matches('}').trim_end());
            files.0.insert("project.hor".into(), manifest.into_bytes());
        }
        let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
        game.step();
        game.step();
        assert_eq!(game.field("Probe", "initial"), Value::Bool(expected));
        assert_eq!(game.field("Probe", "changed"), Value::Bool(!expected));
    }
}

#[test]
fn a_whole_wear_amount_is_a_float_in_every_script_tier() {
    let files = Files::scene(
        r#"behaviour Probe {
            var half: float = -1.0;
            on fixed_tick(dt) {
                let amount: float = scene.Surface.part.wear.effects[0].amount ?? 0.0;
                this.half = amount / 2;
            }
        }"#,
        r#"entity Probe { Probe probe {} }
           entity Surface { Material3D part { wear: { effects: [{ effect: scuffs, amount: 1 }] } } }"#,
    );
    for (tier, mut game) in script_engines(&files) {
        game.step();
        game.step();
        assert_eq!((game.number("half"), game.host.take_output()), (0.5, String::new()), "{tier}");
    }
}

/// A weight that changes over time comes out of a field, a sum or a parameter, not out of a constant.
#[test]
fn a_script_sets_a_shape_weight_with_any_number() {
    let files = Files::scene(
        r#"behaviour Probe {
            var strength: float = 0.5;
            var done: int = 0;
            func smile(of: Animator3D, how: float) { of.set_shape_weight("Smile", how); }
            on fixed_tick(dt) {
                let half = this.strength;
                let of = scene.Figure.part;
                of.set_shape_weight("Smile", 1);
                of.set_shape_weight("Smile", 0.5);
                of.set_shape_weight("Smile", this.strength);
                of.set_shape_weight("Smile", half);
                of.set_shape_weight("Smile", 0.5 + 0.4 * this.strength);
                of.set_shape_weight("Smile", dt);
                this.smile(of, this.strength);
                this.done += 1;
            }
        }"#,
        "entity Probe { Probe probe {} }\nentity Figure { Animator3D part {} }\n",
    );
    for (tier, mut game) in script_engines(&files) {
        game.step();
        game.step();
        assert_eq!((game.number("done"), game.host.take_output().as_str()), (2.0, ""), "{tier}");
    }
}

/// Write values for each float list and read those same properties from a script.
fn float_lists(members: &[Member], on: &str, probe: &mut String) -> String {
    let mut fields = BTreeMap::new();
    for member in members {
        let field = member.name;
        if member.ty == "list<float>" {
            // A scene can't set what only the engine writes.
            if !member.writable {
                continue;
            }
            if let Some(source) = members.iter().find(|field| field.name == member.belongs_to) {
                let values = match source.ty {
                    "list<text>" => "[\"models/one.glb\", \"models/two.glb\"]",
                    "list<vec3>" => "[(-1, 0, 0), (1, 0, 0)]",
                    _ => source.default,
                };
                fields.entry(source.name).or_insert_with(|| values.to_owned());
            }
            fields.insert(field, "[1, 2]".to_owned());
            let read = format!("{on}.{field}[0]");
            let _ = writeln!(probe, "if (core.value.typeof({read}) != \"float\" || {read} / 2 != 0.5) this.missing += \"{on}.{field} \";");
        } else if member.is_group() {
            let nested = float_lists(member.members, &format!("{on}.{field}"), probe);
            if !nested.is_empty() {
                fields.insert(field, format!("{{ {nested} }}"));
            }
        }
    }
    fields.into_iter().map(|(field, value)| format!("{field}: {value}")).collect::<Vec<_>>().join(", ")
}

#[test]
fn whole_numbers_in_component_float_lists_remain_floats_in_every_script_tier() {
    let mut tested = false;
    for (table, dimension) in [(&D2, "2d"), (&D3, "3d")] {
        let mut scene = format!("scene {dimension}\nentity Probe {{ Probe probe {{}} }}\n");
        let mut probe = String::new();
        for component in table.usable() {
            let name = component.name;
            let fields = float_lists(component.members, &format!("scene.Has{name}.part"), &mut probe);
            if !fields.is_empty() {
                let _ = writeln!(scene, "entity Has{name} {{ {name} part {{ {fields} }} }}");
            }
        }
        if probe.is_empty() {
            continue;
        }
        tested = true;
        let script = format!("behaviour Probe {{ var missing: text = \"not run\"; on fixed_tick(dt) {{ this.missing = \"\";\n{probe}}} }}");
        let files = Files::new(&[("scripts/Probe.hor", &script), ("scenes/Main.scene.hor", &scene)]);
        for (tier, mut game) in script_engines(&files) {
            game.step();
            game.step();
            assert_eq!((game.text("missing").as_str(), game.host.take_output().as_str()), ("", ""), "{dimension} {tier}");
        }
    }
    assert!(tested, "the schema contains no component float list to check");
}

/// The compiler gives what a call leaves out only while it can follow a component back to its entity. One that comes
/// out of a list, or was handed on, is called with what stands there, so the prelude has to have the rest itself.
#[test]
fn a_component_that_was_handed_on_can_be_asked_for_less_too() {
    let (mut body, mut scene, mut count) = (String::new(), String::from("entity Probe { Probe probe {} }\nentity Floor {}\n"), 0);
    for component in components_here() {
        let name = component.name;
        let _ = writeln!(scene, "entity Has{name} {{ position: (0, 9, 0), {name} part {{}} }}");
        for method in component.members.iter().filter(|m| m.kind == MemberKind::Method) {
            let needed = method.params.iter().filter(|p| !p.optional);
            let needed = needed.map(|p| argument(p.name, p.ty, p.values)).collect::<Vec<_>>().join(", ");
            if method.params.iter().any(|p| p.optional) {
                let _ = writeln!(body, "held = [scene.Has{name}.part]; held[0].{}({needed}); this.done += 1;", method.name);
                count += 1;
            }
        }
    }
    let script = format!(
        "behaviour Probe {{ var done: int = 0; func calm(of: Animator3D) {{ of.play(\"run\"); }}
        on fixed_tick(dt) {{ this.done = 0; this.calm(scene.HasAnimator3D.part); var held: dynamic = [];\n{body} }} }}"
    );
    let mut files = Files::scene(&script, &scene);
    files.0.insert("environments/cave.environment.hor".into(), CAVE.into());
    files.0.insert("clothes/jacket.garment.hor".into(), JACKET.into());
    let mut games = vec![boot(&files, "scenes/Main.scene.hor", on_the_vm)];
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    games.push(boot_compiled(&files));
    assert!(count > 5, "{body}");
    for mut game in games {
        for _ in 0..2 {
            game.step();
            assert_eq!((game.number("done"), game.host.take_output().as_str()), (f64::from(count), ""), "{}", game.host.tier());
        }
    }
}

/// HIDL checks this script with a prelude of its own. Here it runs with the real one, so that the two can't drift apart.
#[test]
fn the_script_that_calls_everything_runs_to_its_end() {
    for is_3d in [false, true] {
        let world = if is_3d { "3d" } else { "2d" };
        let (scene, calls) = without_what_is_missing(schema::every_part(is_3d), schema::every_call(is_3d));
        let mut files = Files::new(&[
            ("scripts/Calls.hor", &calls),
            ("scenes/Main.scene.hor", &scene),
            ("scenes/cave.scene.hor", &format!("scene {world}\nentity Hall {{ Hall hall {{}} }}\n")),
            ("prefabs/cave.prefab.hor", &format!("prefab {world}\nentity Cave {{ Cave cave {{}} }}\n")),
            ("environments/cave.environment.hor", CAVE),
            ("clothes/jacket.garment.hor", JACKET),
        ]);
        let manifest = "project {\n name: \"Calls\",\n namespace: Calls,\n version: 1.0.0,\n typing: checked,\n layers: [ground],\n tags: [coin],\n}\n";
        files.0.insert("project.hor".into(), manifest.as_bytes().to_vec());
        files.0.insert("assets/tone.wav".into(), tone());
        let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
        // It waits for each cutscene that it plays, and stands at `input.next_button()` until the player presses one. Its last
        // line is `quit()`.
        let (mut was_asked, mut has_quit) = (false, false);
        for _ in 0..200 {
            match game.host.wants_button() {
                true => game.step_with(&a_button()),
                false => game.step(),
            }
            was_asked |= game.host.wants_button();
            has_quit |= game.host.take_quit();
        }
        assert_eq!((was_asked, has_quit, game.host.take_output().as_str()), (true, true, ""), "{world}");
    }
}

/// The engine's own component types for 3D, under the names documents use.
fn registered() -> Vec<String> {
    let components = Registry::standard().components().into_iter();
    components.map(|c| c.short_name).filter(|name| name.ends_with("3D") || name == "Weather").collect()
}

/// `hidl check` says that a component of a 2D game has no such member when the table has none. So the table has
/// everything a script can read or write there, and nothing else.
#[test]
fn the_table_of_the_2d_components_is_what_scripts_find() {
    let registry = Registry::standard();
    let mut body = String::new();
    let mut scene = String::from("scene 2d\nentity Probe { Probe probe {} }\n");
    // Every entity has a transform. It is no part of it that a script finds.
    for component in D2.components.iter().filter(|c| c.name != "Transform2D") {
        let name = component.name;
        for property in registry.properties(name).unwrap() {
            let snake: String = (property.name.char_indices())
                .flat_map(|(at, c)| (at > 0 && c.is_uppercase()).then_some('_').into_iter().chain(c.to_lowercase()))
                .collect();
            assert!(component.members.iter().any(|m| m.name == snake), "{name}.{snake} is not in the table");
        }
        // A map is the only one that needs a file.
        let given = if name == "Tilemap2D" { "asset: \"maps/small.tmx\"" } else { "" };
        let _ = writeln!(scene, "entity Has{name} {{ {name} part {{ {given} }} }}");
        for member in component.members.iter().filter(|m| m.kind != MemberKind::Event) {
            // What can only be read is there once a document has set it.
            if member.writable || member.kind == MemberKind::Method {
                let _ = writeln!(body, "seen = scene.Has{name}.part.{};", member.name);
            }
        }
    }
    let map = r#"<map version="1.0" orientation="orthogonal" width="1" height="1" tilewidth="8" tileheight="8"></map>"#;
    let script = format!(
        "behaviour Probe {{ var ran: int = 0; on fixed_tick(dt) {{ var seen: dynamic = null;\n{body} this.ran += 1; }} }}"
    );
    let files = [("scripts/Probe.hor", script.as_str()), ("scenes/Main.scene.hor", &scene), ("maps/small.tmx", map)];
    let mut game = boot(&Files::new(&files), "scenes/Main.scene.hor", on_the_vm);
    game.step();
    assert_eq!((game.number("ran"), game.host.take_output().as_str()), (1.0, ""));
}

/// The compiler refuses this. It can't know what `query` finds, though, so the game says it as well, once.
#[test]
fn a_member_that_is_not_there_is_a_fault_when_a_script_sets_or_reads_it() {
    let flat = "scene 2d
        entity Probe { Probe probe {}, Purse purse {} }
        entity A { tags: [crate], Sprite2D look {} }";
    let deep = "scene 3d
        entity Probe { Probe probe {}, Purse purse {} }
        entity A { tags: [crate], OmniLight3D look {}, Collider3D hull {} }";
    let at = "has no 'at'. Use 'position'.";
    for (scene, line, why) in [
        (flat, "it.look.order = 3;", "Sprite2D has no member 'order'. Did you mean 'order_in_layer'?"),
        (flat, "this.seen = it.look.tnit;", "Sprite2D has no member 'tnit'. Did you mean 'tint'?"),
        (flat, "it.at = vec2(1, 1);", &format!("'A' {at}")),
        (flat, "it.pose.at = vec2(1, 1);", &format!("Pose {at}")),
        (flat, "it.score = 1;", "'A' has no member 'score'."),
        (flat, "scene.score = 1;", "scene has no member 'score'."),
        (flat, "nodes.score = 1;", "nodes has no member 'score'."),
        (flat, "var pad = input; pad.jump = true;", "input has no member 'jump'."),
        (flat, "var all = world; all.score = 1;", "world has no member 'score'."),
        (flat, "scene.Probe.purse.coisn = 1;", "Purse has no member 'coisn'. Did you mean 'coins'?"),
        (deep, "it.transform.at = vec3(3, 1, 0);", &format!("Transform3D {at}")),
        (deep, "this.seen = it.transform.at;", &format!("Transform3D {at}")),
        (deep, "it.world_positon = vec3(3, 1, 0);", "'A' has no member 'world_positon'. Did you mean 'world_position'?"),
        (deep, "it.transform.forward = vec3(1, 0, 0);", "V004 'forward' is read-only."),
        (deep, "it.id = 3;", "V004 'id' is read-only."),
        (deep, "it.transform.matrix = 3; it.transform.position = vec3(0, 0, 0);", "V004 'matrix' is read-only."),
        (flat, "it.id = 3;", "V004 'id' is read-only."),
        (flat, "it.look.smooth = true;", "V004 'smooth' is read-only."),
        (deep, "it.look.brightness = 3;", "OmniLight3D has no member 'brightness'."),
        (deep, "it.hull.radus = 3;", "Collider3D has no member 'radus'. Did you mean 'radius'?"),
    ] {
        let script = format!(
            "behaviour Purse {{ var coins = 0; }}
            behaviour Probe {{ var seen = null; on fixed_tick(dt) {{ for (it in world.query(crate)) {{ {line} }} }} }}"
        );
        let files = Files::new(&[("scripts/Probe.hor", &script), ("scenes/Main.scene.hor", scene)]);
        let native = |project, assets| GameplayHost::for_project(project, assets).unwrap();
        for mut game in [
            boot(&files, "scenes/Main.scene.hor", on_the_vm),
            boot(&files, "scenes/Main.scene.hor", native),
        ] {
            let fault = game.host.fixed_tick(&mut game.world, DT, &TickInput::default()).expect_err(line);
            assert!(fault.message.contains(why), "{line} {}", fault.message);
        }
    }
}

/// `input` can do in 3D all that it does in 2D.
#[test]
fn a_player_changes_a_key() {
    let script = r#"behaviour Probe {
    var shown: text = "";
    on fixed_tick(dt) {
        if (input.pressed(menu)) this.change();
        if (input.pressed(use)) input.reset(jump);
    }
    func change() {
        let button = await input.next_button();
        input.rebind(jump, button);
        this.shown = $"{input.buttons_of(jump)[0]} {input.buttons_of(use).length}";
    }
}"#;
    let mut files = Files::scene(script, "entity Probe { Probe probe {} }");
    let manifest = "project { name: \"Test\", namespace: Test, version: 0.1.0, typing: loose, actions: { jump: [Space, Pad.A], use: [E], menu: [M] } }";
    files.0.insert("project.hor".to_owned(), manifest.as_bytes().to_vec());
    let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
    let jump = |game: &mut Game| {
        let all = game.host.take_buttons()?;
        all.into_iter().find(|(name, _)| name == "jump").map(|(_, list)| list)
    };
    let mut press = |action: &str, button: Option<&str>| {
        let input = ["menu", "use"].into_iter().fold(TickInput::default(), |input, name| {
            input.with(name, 0.0, name == action, name == action)
        });
        game.step_with(&TickInput { button: button.map(str::to_owned), ..input });
        (game.host.wants_button(), jump(&mut game), game.text("shown"))
    };
    assert_eq!(press("menu", None), (true, Some("Space, Pad.A".into()), String::new()));
    assert_eq!(press("", Some("E")), (false, Some("E, Pad.A".into()), "E 0".into()));
    assert_eq!(press("use", None), (false, Some("Space, Pad.A".into()), "E 0".into()));
}

#[test]
fn a_member_that_the_engine_surely_does_not_have_stops_the_build() {
    let deep = "scene 3d entity Probe { Probe probe {} }";
    let flat = "scene 2d entity Probe { Probe probe {} }";
    let at = "has no 'at'. Use 'position'.";
    let cases: [(&str, &str, &str); 13] = [
        (deep, "me.transform.at = vec3(3, 1, 0);", &format!("P007 'me.transform' {at}")),
        (deep, "this.seen = me.transform.at;", &format!("P007 'me.transform' {at}")),
        (deep, "let pose = me.transform; pose.at = vec3(3, 1, 0);", &format!("P007 'pose' {at}")),
        (deep, "me.at = vec3(3, 1, 0);", &format!("P007 'me' {at}")),
        (deep, "scene.Probe.at = vec3(3, 1, 0);", &format!("P007 'scene.Probe' {at}")),
        (deep, "me.transform.scael = vec3(1, 1, 1);", "T019 'me.transform' has no member 'scael'. Did you mean 'scale'?"),
        (deep, "me.transform.forward = vec3(1, 0, 0);", "T010 'forward' is read-only."),
        (deep, "this.seen = physics3d.gravity;", "T019 'physics3d' has no member 'gravity'."),
        (deep, "input.capture(true);", "T019 'input' has no member 'capture'. Did you mean 'capture_mouse'?"),
        (deep, "pipeline3d.exposure = 1.0;", "T019 'pipeline3d' has no member 'exposure'."),
        (flat, "me.at = vec2(3, 1);", &format!("P007 'me' {at}")),
        (flat, "me.pose.at = vec2(3, 1);", &format!("P007 'me.pose' {at}")),
        (flat, "let on = input.is_down(\"jump\");", "T019 'input' has no member 'is_down'."),
    ];
    for (scene, line, why) in cases {
        let script = format!("behaviour Probe {{ var seen = null; on fixed_tick(dt) {{ {line} }} }}");
        let files = Files::new(&[("scripts/Probe.hor", &script), ("scenes/Main.scene.hor", scene)]);
        let made = GameplayHost::for_project(files.project(), Some(files.assets("scenes/Main.scene.hor")));
        let error = made.err().unwrap_or_else(|| panic!("{line} was accepted")).to_string();
        assert!(error.contains(why), "{line} {error}");
    }
}

fn load(registry: &Registry, text: &str) -> (World, SpawnReport) {
    let mut world = World::new();
    let report = SceneSpec::parse(text).unwrap().apply(&mut world, registry);
    (world, report)
}

#[test]
fn the_table_and_the_registry_have_the_same_components() {
    let registry = Registry::standard();
    // Those that the table still hides are compared too, so that they agree on the day they are shown.
    let mut listed: Vec<_> = D3.components.iter().map(|c| c.name.to_owned()).collect();
    let mut registered = registered();
    listed.sort();
    registered.sort();
    assert_eq!(listed, registered);

    // The registry has the whole name of a field in a group, `fog.density`.
    let fields = |c: &'static Component| -> Vec<(String, &'static Member)> {
        let is_written = |m: &&Member| m.kind == MemberKind::Field && !m.default.is_empty();
        let whole = |m: &'static Member| match m.is_group() {
            true => m.members.iter().filter(is_written).map(|own| (format!("{}.{}", m.name, own.name), own)).collect(),
            false => vec![(m.name.to_owned(), m)],
        };
        c.members.iter().filter(is_written).flat_map(whole).collect()
    };
    let mut count = 0;
    for component in D3.components {
        let name = component.name;
        let known = registry.properties(name).unwrap();
        let names = |list: &mut dyn Iterator<Item = String>| {
            let mut names: Vec<_> = list.collect();
            names.sort();
            names
        };
        // The switch every component has is no property of the type, unless the type has one of its own.
        let switch = (!registry.component_knows(name, "enabled")).then_some("enabled");
        let expected = names(&mut known.iter().map(|p| p.name).chain(switch).map(str::to_owned));
        assert_eq!(names(&mut fields(component).into_iter().map(|(name, _)| name)), expected, "{name}");
        // Its defaults, written out, are what it has without them.
        let mut written = String::new();
        let mut blocks: BTreeMap<&str, String> = BTreeMap::new();
        let all = fields(component);
        for (whole, field) in &all {
            let kind = match known.iter().find(|p| p.name == whole) {
                Some(property) => property.kind,
                None => PropertyKind::Bool,
            };
            let fits = match (field.ty, kind) {
                ("choice", PropertyKind::Choice(values)) => values == field.values,
                ("float", PropertyKind::Float) | ("angle", PropertyKind::Angle) | ("int", PropertyKind::Int) | ("bool", PropertyKind::Bool) => true,
                ("float?", PropertyKind::MaybeFloat) | ("int?", PropertyKind::MaybeInt) => true,
                ("text", PropertyKind::Text) | ("asset", PropertyKind::Asset) | ("color", PropertyKind::Color) => true,
                ("vec2", PropertyKind::Vec2) | ("vec3", PropertyKind::Vec3) | ("vec4", PropertyKind::Vec4) => true,
                ("layers" | "list<vec3>" | "list<vec4>" | "list<float>" | "list<text>" | "list<WearEffect3D>", PropertyKind::Array) => true,
                _ => false,
            };
            assert!(fits, "{name}.{whole} is {} here and {kind:?} there", field.ty);
            let place = whole.split_once('.').map_or(&mut written, |(group, _)| blocks.entry(group).or_default());
            let _ = write!(place, " {}: {},", field.name, field.default);
            count += 1;
        }
        written.extend(blocks.iter().map(|(group, fields)| format!(" {group}: {{{fields} }},")));
        let (plain, report) = load(&registry, &format!("scene 3d entity E {{ {name} c {{}} }}"));
        assert!(report.is_clean(), "{report:?}");
        let (full, report) = load(&registry, &format!("scene 3d entity E {{ {name} c {{{written} }} }}"));
        assert!(report.is_clean(), "{report:?}");
        let read = |world: &World| registry.read_component(world, world.find("E").unwrap(), name).unwrap();
        assert_eq!(read(&plain), read(&full), "{name}");
    }
    // Later work adds fields. It may not take any away, or old scenes would lose them.
    assert!(listed.len() >= 15 && count >= 126, "{} components, {count} fields", listed.len());
}

/// `hidl check` takes a function with one of these names for one that the engine calls, so there has to be a test in which the
/// engine does. The functions that a script calls are all tried by `the_script_that_calls_everything_runs_to_its_end`.
#[test]
fn every_event_of_the_tables_is_in_a_test() {
    let breaking = include_str!("gameplay3d_runtime/breaking.rs");
    let tests = [include_str!("gameplay2d_runtime.rs"), include_str!("gameplay3d_runtime.rs"), include_str!("game_layouts.rs"), breaking];
    for event in D2.calls.iter().chain(D3.calls).filter(|event| schema::not_yet(event.name).is_none()) {
        let hears = format!("func {}(", event.name);
        assert!(tests.iter().any(|test| test.contains(&hears)), "no script of a test has {}", event.name);
    }
}

// ---- what scripts ask for -------------------------------------------------------------------

const FLOOR: &str = "entity Floor { position: (0, -0.5, 0), layer: world, PrototypeBlock3D block { size: (40, 1, 40) } }\n";

#[test]
fn physics_steps_once_per_tick_with_the_gravity_of_the_scene() {
    let mut game = Game::new(
        "behaviour Probe { var ticks: int = 0; on fixed_tick(dt) { this.ticks += 1; } }",
        "settings { gravity: (0, -6, 3) }
        entity Probe { Probe probe {} }
        entity Ball { position: (0, 100, 0), RigidBody3D body {}, Collider3D hull { shape: sphere } }",
    );
    assert_eq!(game.world.resources.get::<Physics3D>().unwrap().gravity(), Vec3::new(0.0, -6.0, 3.0));
    for _ in 0..60 {
        game.step();
    }
    let ball = game.entity("Ball");
    // Twice the steps would give twice the speed.
    let velocity = game.world.get::<RigidBody3D>(ball).unwrap().velocity;
    assert!(velocity.distance(Vec3::new(0.0, -6.0, 3.0)) < 0.01, "{velocity}");
    let fallen = 100.0 - game.at("Ball").y;
    assert!((3.0..3.1).contains(&fallen), "{fallen}");
    assert_eq!(game.number("ticks"), 60.0);
}

#[test]
fn queries_take_layers_by_name_and_leave_the_asker_out() {
    const SCENE: &str = "
        entity Probe { position: (0, 1, 0), layer: actors, Probe probe {}, Collider3D hull { layer: actors } }
        entity Shelf { position: (0, 5, 0), Collider3D hull { layer: camera_blockers, size: (4, 1, 4) } }
        entity Crate { position: (6, 1, 0), tags: [crate], Collider3D hull { layer: [actors, camera_blockers] } }";
    let mut game = Game::new(
        r#"behaviour Probe {
    var down: text = "";
    var up: text = "";
    var wide: text = "";
    var around: int = -1;
    var pushed: float = 0.0;
    on fixed_tick(dt) {
        let from = me.transform.position;
        let below = physics3d.raycast(from, vec3(0.0, -1.0, 0.0), 9.0);
        if (below != null) { this.down = below.entity.name; this.pushed = below.distance; }
        let past = physics3d.raycast(from, distance: 9.0, layer: "world", direction: vec3(0.0, 1.0, 0.0));
        let above = physics3d.sweep_sphere(from, vec3(0.0, 1.0, 0.0), 9.0, 0.2, layers.camera_blockers);
        this.up = (past == null ? "nothing " : "something ") + above.entity.name;
        let side = physics3d.sweep_capsule(from, vec3(1.0, 0.0, 0.0), 9.0, 0.2, 1.0, ["actors", "camera_blockers"]);
        this.wide = side.entity.name;
        this.around = physics3d.overlap(from, 8.0, "camera_blockers").length;
    }
}"#,
        &format!("{FLOOR}{SCENE}"),
    );
    // The first tick already asks the world as it was loaded.
    game.step();
    assert_eq!(game.text("down"), "Floor");
    assert!((game.number("pushed") - 1.0).abs() < 0.01, "from the feet of the probe to the floor");
    assert_eq!(game.text("up"), "nothing Shelf");
    assert_eq!(game.text("wide"), "Crate");
    assert_eq!(game.number("around"), 2.0);
}

#[test]
fn a_script_asks_a_ground_which_layer_lies_there() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var left: text = "";
    var right: text = "";
    var bare: text = "";
    func said(under: dynamic): text => under == null ? "nothing" : $"{under.name} {under.paint} {under.weight > 0.99}";
    on fixed_tick(dt) {
        this.left = this.said(scene.Yard.ground.under(scene.Yard.world_position + vec3(-5.0, 0.0, 0.0)));
        this.right = this.said(scene.Yard.ground.under(scene.Yard.world_position + vec3(5.0, 0.0, 0.0)));
        this.bare = this.said(scene.Bare.ground.under(vec3(0.0, 0.0, 0.0)));
    }
}"#,
        "entity Probe { Probe probe {} }
        entity Yard { position: (30, 0, 0), Terrain3D ground { mask: \"masks/yard.png\", size: (20, 20) },
            TerrainLayer3D earth { paint: base }, TerrainLayer3D cobbles { paint: red } }
        entity Bare { Terrain3D ground { }, TerrainLayer3D sand { paint: base } }",
    );
    game.step();
    assert_eq!((&*game.text("left"), &*game.text("bare")), ("nothing", "sand base true"), "the mask isn't read yet");
    let mut paint = GroundPaint::new([64, 64], Vec2::splat(20.0));
    while paint.dab(Vec2::new(5.0, 0.0), 3.0, GroundPart3D::Red, 1.0, 1.0).is_some() {}
    let masks = game.world.resources.get_or_default::<GroundMasks3D>();
    masks.paint(&AssetPath::new("masks/yard.png"), &paint, None);
    game.step();
    assert_eq!((&*game.text("left"), &*game.text("right")), ("earth base true", "cobbles red true"));
    let masks = game.world.resources.get::<GroundMasks3D>().unwrap();
    assert!(masks.painted(&AssetPath::new("masks/yard.png")).is_some(), "the world has its masks back");
}

const SKY: &str = "entity Sky { Environment3D environment { wind: { strength: 0.5, gusts: 0 }, weather: { rain: 0.5, clouds: 0.25, temperature: 8 } } }\n";

#[test]
fn a_script_reads_and_sets_the_weather() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on ready { this.log += $"{weather.rain} {weather.clouds} {weather.temperature} {weather.dry_time} "; }
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 { weather.rain = 0; weather.wind_direction = 90deg; weather.dry_time = 20; }
        if this.tick == 2 { this.log += $"{weather.rain} "; }
        if this.tick == 3 { this.log += $"{weather.rain} {weather.clouds} {weather.wind_at(me.position).z > 5} "; }
        if this.tick == 4 { weather.change(rain: 1, clouds: 0); this.log += $"{weather.rain} {weather.clouds} "; }
        if this.tick == 40 { this.log += $"{weather.wind_at(me.position).z > 5}"; }
    }
}"#,
        &format!("{SKY}entity Probe {{ Probe probe {{}} }}"),
    );
    (0..40).for_each(|_| game.step());
    // The wind takes a moment to turn, so that plants lean over to the other side and don't jump there.
    assert_eq!(game.text("log"), "0.5 0.25 8 180 0 0 0.25 false 1 0 true");
    // The scene says the same from now on, or the next tick would go back.
    let own = game.world.get::<Weather>(game.entity("Sky")).unwrap();
    assert_eq!((own.rain, own.clouds, own.wind_direction, own.dry_time), (1.0, 0.0, 90.0, 20.0));
}

#[test]
fn a_script_brings_mist_and_calls_lightning() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on ready {
        weather.fog = 0.25;
        this.log += $"{weather.fog} {weather.thunder} {weather.puddles} {weather.snow_depth} ";
        pipeline3d.soft_flashes = true;
    }
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 { weather.fog = 0.5; weather.change(thunder: 1); this.log += $"{weather.fog} {weather.thunder} "; }
        if this.tick == 3 { weather.change(fog: 0, thunder: 0, time: 1s); }
        if this.tick == 10 { weather.lightning(at: vec3(10, 0, -300)); weather.lightning(); }
        if this.tick == 90 { this.log += $"{weather.fog} {weather.thunder}"; }
    }
}"#,
        "entity Sky { Environment3D environment { weather: { rain: 0.5, thunder: 0.75, volume: 0 } } }\nentity Probe { Probe probe {} }",
    );
    game.host.record_history(200);
    let strikes = |game: &Game| game.world.resources.get::<WeatherNow>().unwrap().lightning().strikes().copied().collect::<Vec<_>>();
    let mut states = Vec::new();
    for tick in 1..=100 {
        let before = if tick == 1 { vec![] } else { strikes(&game) };
        game.step();
        states.push(game.state());
        if tick == 10 {
            let new = strikes(&game).split_off(before.len());
            assert_eq!(new[0].ground, Ground::At(Vec3::new(10.0, 0.0, -300.0)), "the first one that was asked for is the first");
            assert!(matches!(new[1].ground, Ground::FromEye(_)) && new[1].begun == new[0].begun);
        }
    }
    assert_eq!(game.text("log"), "0.25 0.75 0.5 0 0.5 1 0 0");
    assert!(game.host.pipeline3d().soft_flashes);
    assert_eq!(game.world.get::<Weather>(game.entity("Sky")).unwrap().volume, 0.0);
    // Going back over a strike takes it away, and going on brings the same one.
    let all = strikes(&game);
    game.host.rewind_to_tick(&mut game.world, 8).unwrap();
    assert!(strikes(&game).len() + 2 <= all.len());
    for state in &states[8..] {
        game.step();
        assert!(game.state() == *state, "tick {} went another way", game.host.tick());
    }
    assert_eq!((strikes(&game), game.host.take_output().as_str()), (all, ""));
}

#[test]
fn a_scene_goes_over_to_a_preset_in_a_file() {
    let script = r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on ready {
        let there = await environment.blend_to(environments.storm, 1s);
        this.log += $"storm {there} {this.tick} ";
        this.log += $"wrong {await environment.blend_to(environments.wrong, 1s)} ";
        await environment.blend_to(environments.calm);
        this.log += $"calm {environment.fog.density} {weather.rain}";
    }
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 10 { environment.bloom.intensity = 0.5; }
    }
}"#;
    let scene = "scene 3d\nentity Sky { Environment3D environment { time_of_day: 23, day_length: 240, fog: { density: 0.01 },
        weather: { rain: 0.1 }, bloom: { intensity: 0.1 } } }\nentity Probe { Probe probe {} }";
    let files = Files::new(&[
        ("scripts/Probe.hor", script),
        ("scenes/Main.scene.hor", scene),
        ("environments/rain.environment.hor", "environment Rain { weather: { rain: 0.9 }, fog: { density: 0.2 }, bloom: { intensity: 0.9 } }"),
        ("environments/storm.environment.hor", "environment Storm: environments.rain { time_of_day: 1, fog: { density: 0.05 } }"),
        ("environments/wrong.environment.hor", "environment Wrong { fog: { density }, }"),
        ("environments/calm.environment.hor", "environment Calm { weather: { rain: 0 }, fog: { density: 0 } }"),
    ]);
    let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
    game.host.record_history(200);
    let sky = game.entity("Sky");
    let now = |game: &Game| {
        let own = game.world.get::<Environment3D>(sky).unwrap();
        (own.time_of_day.unwrap(), own.fog.density, own.bloom.intensity)
    };
    let mut states = Vec::new();
    for tick in 1..=80 {
        game.step();
        states.push(game.state());
        let (time, fog, bloom) = now(&game);
        match tick {
            // Half of the way, past midnight.
            31 => assert!((time < 0.1 || time > 23.9) && (0.028..0.033).contains(&fog) && bloom == 0.5, "{time} {fog} {bloom}"),
            // The day goes on from where the storm has brought it, a tenth of an hour in a second.
            80 => assert!((1.0..1.06).contains(&time) && bloom == 0.5, "{time} {bloom}"),
            _ => {}
        }
    }
    let log = game.text("log");
    assert!(log.starts_with("storm true 6") && log.ends_with("wrong false calm 0 0"), "{log}");
    let said = game.host.take_output();
    assert!(said.contains("environments/wrong.environment.hor:1:"), "{said}");
    // The volumes of the scene find those that can be read.
    let presets = game.world.resources.get::<EnvironmentPresets3D>().unwrap();
    let there = ["rain", "storm", "calm", "wrong"].map(|name| presets.get(&AssetPath::new(&format!("environments/{name}.environment.hor"))).is_some());
    assert_eq!(there, [true, true, true, false]);
    // The same way once more after a step back into the middle of it.
    game.host.rewind_to_tick(&mut game.world, 20).unwrap();
    for state in &states[20..] {
        game.step();
        assert!(game.state() == *state, "tick {} went another way", game.host.tick());
    }
}

#[test]
fn a_script_is_told_of_each_part_of_the_day() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    on ready { this.log += $"{environment.day_phase} "; }
    func on_day_phase(phase) {
        this.log += $"{phase} {environment.day_phase == phase} ";
        if phase == day { environment.time_of_day = 17; }
    }
}"#,
        "entity Sky { Environment3D environment { time_of_day: 4, day_length: 24 } }\nentity Probe { Probe probe {} }",
    );
    (0..600).for_each(|_| game.step());
    assert_eq!(game.text("log"), "night dawn true day true dusk true night true ");
    // A scene whose light is a lamp of its own has no part of the day.
    let mut game = Game::new(
        "behaviour Probe { var none: bool = false; on ready { this.none = environment.day_phase == null; } }",
        "entity Sky { Environment3D environment {} }\nentity Probe { Probe probe {} }",
    );
    game.step();
    assert_eq!(game.field("Probe", "none"), Value::Bool(true));
}

/// Whoever calls a function that waits waits with it. So the three changes that go on at the same time belong to three behaviours.
#[test]
fn a_script_waits_for_the_weather() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    var rain: float = 0;
    on ready { let there = await weather.change(rain: 1, time: 500ms); this.log += $"rain {there} {this.tick} "; }
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 10 { weather.clouds = 0.5; }
        this.rain = weather.rain;
    }
}
behaviour Taken {
    expects { probe: Probe }
    on ready { let there = await weather.change(clouds: 1, time: 2s); me.probe.log += $"clouds {there} {me.probe.tick} "; }
}
behaviour Stopped {
    on ready {
        let task = weather.change(snow: 1, time: 1s);
        await 20fr;
        task.stop();
    }
}"#,
        &format!("{SKY}entity Probe {{ Probe probe {{}}, Taken taken {{}}, Stopped stopped {{}} }}"),
    );
    game.host.record_history(200);
    let mut states = Vec::new();
    for _ in 0..60 {
        game.step();
        states.push(game.state());
    }
    let log = game.text("log");
    assert!(log.starts_with("clouds false 1") && log.contains("rain true 3"), "{log}");
    let now = game.world.resources.get::<WeatherNow>().unwrap().outside();
    assert_eq!((now.rain, now.clouds), (1.0, 0.5));
    assert!(now.snow > 0.05 && now.snow < 0.6, "it stopped on its way, at {}", now.snow);
    // Into the middle of all three and on from there.
    game.host.rewind_to_tick(&mut game.world, 5).unwrap();
    assert!(game.number("rain") > 0.5 && game.number("rain") < 0.7);
    for state in &states[5..] {
        game.step();
        assert!(game.state() == *state, "tick {} went another way", game.host.tick());
    }
}

/// A change that a paused task began has as much time left afterwards as it had.
#[test]
fn a_paused_task_holds_the_change_of_the_weather() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    var rain: float = 0;
    var storm: Task? = null;
    on ready { this.storm = this.storms(); }
    on fixed_tick(dt) {
        this.tick += 1;
        if (this.tick == 10) { this.hold(true); }
        if (this.tick == 30) { this.hold(false); }
        this.rain = weather.rain;
    }
    func hold(paused: bool) { let storm = this.storm; if (storm != null) { storm.paused = paused; } }
    async func storms() { let there = await weather.change(rain: 1, time: 500ms); this.log = $"{there} {this.tick}"; }
}"#,
        &format!("{SKY}entity Probe {{ Probe probe {{}} }}"),
    );
    game.host.record_history(200);
    let mut rain = vec![];
    for _ in 0..70 {
        game.step();
        rain.push(game.number("rain"));
    }
    assert!(rain[9] > rain[5] && rain[9] < 0.9, "{rain:?}");
    assert!(rain[10..=29].iter().all(|now| *now == rain[10]), "{rain:?}");
    assert!(rain[31] > rain[29], "{rain:?}");
    let arrived = rain.iter().position(|now| *now == 1.0).unwrap();
    assert!((50..=54).contains(&arrived), "{arrived} {rain:?}");
    let log = game.text("log");
    assert!(log.starts_with("true 5"), "{log}");
    game.host.rewind_to_tick(&mut game.world, 20).unwrap();
    let mut again = vec![];
    for _ in 20..70 {
        game.step();
        again.push(game.number("rain"));
    }
    assert_eq!(again, rain[20..]);
    assert_eq!(game.text("log"), log);
}

#[test]
fn who_only_reads_the_weather_leaves_it_as_the_scene_says() {
    let files = Files::new(&[
        (
            "scripts/Probe.hor",
            r#"behaviour Probe {
    var log: text = "";
    on fixed_tick(dt) { this.log = $"{weather.gusts} {weather.rain} {weather.temperature} {weather.dry_time}"; }
}"#,
        ),
        ("scenes/Rain.scene.hor", &format!("scene 3d\n{SKY}entity Probe {{ Probe probe {{}} }}")),
        (
            "scenes/Sun.scene.hor",
            "scene 3d\nentity Sky { Environment3D environment { wind: { gusts: 0.25 }, weather: { temperature: 30, dry_time: 60 } } }\nentity Probe { Probe probe {} }",
        ),
        ("scenes/Plain.scene.hor", "scene 3d\nentity Probe { Probe probe {} }"),
    ]);
    let mut game = boot(&files, "scenes/Rain.scene.hor", on_the_vm);
    let own = |game: &Game| {
        let own = game.world.get::<Weather>(game.entity("Sky")).unwrap();
        (own.gusts, own.rain, own.temperature, own.dry_time)
    };
    (0..3).for_each(|_| game.step());
    assert_eq!((own(&game), game.text("log").as_str()), ((0.0, 0.5, 8.0, 180.0), "0 0.5 8 180"));
    // The object still has the rain when the next scene begins.
    game.go(&files, "scenes/Sun.scene.hor");
    (0..3).for_each(|_| game.step());
    assert_eq!((own(&game), game.text("log").as_str()), ((0.25, 0.0, 30.0, 60.0), "0.25 0 30 60"));
    game.go(&files, "scenes/Plain.scene.hor");
    (0..3).for_each(|_| game.step());
    assert_eq!((game.text("log").as_str(), game.host.take_output().as_str()), ("1 0 15 180", ""));
}

#[test]
fn a_change_of_the_weather_ends_with_its_scene() {
    let files = Files::new(&[
        (
            "scripts/Probe.hor",
            r#"var kept: dynamic = null;
var last: dynamic = null;
behaviour Probe(second: bool = false) {
    var log: text = "";
    on ready {
        if this.second { let there = await kept; let after = await last; this.log += $"{there} {after}"; }
        else { kept = weather.change(rain: 1, time: 10s); }
    }
    on destroy { last = weather.change(snow: 1); }
}"#,
        ),
        ("scenes/One.scene.hor", "scene 3d\nentity Sky { Environment3D environment {} }\nentity Probe { Probe probe { } }"),
        ("scenes/Two.scene.hor", "scene 3d\nentity Sky { Environment3D environment {} }\nentity Probe { Probe probe { second: true } }"),
    ]);
    let mut game = boot(&files, "scenes/One.scene.hor", on_the_vm);
    (0..3).for_each(|_| game.step());
    game.go(&files, "scenes/Two.scene.hor");
    (0..4).for_each(|_| game.step());
    assert_eq!((game.text("log").as_str(), game.host.take_output().as_str()), ("false false", ""));
    let own = game.world.get::<Weather>(game.entity("Sky")).unwrap();
    assert_eq!((own.rain, own.snow), (0.0, 0.0), "what the old scene wanted comes to the new one");
}

#[test]
fn who_is_destroyed_can_still_ask_the_world_and_change_the_weather() {
    for change in ["rain: 1", "rain: 1, time: 0.1s"] {
        let script = r#"var told: text = "";
behaviour Boss {
    on destroy {
        weather.change(CHANGE);
        weather.clouds = 0.75;
        let below = physics3d.raycast(vec3(40, 5, 0), vec3(0, -1, 0), 9);
        told = $"{water3d.surface_height(vec3(1, 7, 0)) != null} {below?.surface}";
    }
}
behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 { destroy(scene.Boss); }
        this.log = told;
    }
}"#;
        let mut game = Game::new(
            &script.replace("CHANGE", change),
            "entity Sky { Environment3D environment {} }
            entity Probe { Probe probe {} }
            entity Boss { Boss boss {} }
            entity Lake { Water3D water { size: (20, 5, 20), waves: 0 } }
            entity Plate { position: (40, 0, 0), Collider3D hull { size: (4, 0.2, 4), surface: metal } }",
        );
        (0..12).for_each(|_| game.step());
        assert_eq!(game.text("log"), "true metal", "{change}");
        let own = game.world.get::<Weather>(game.entity("Sky")).unwrap();
        assert_eq!((own.rain, own.clouds), (1.0, 0.75), "{change}");
        let now = game.world.resources.get::<WeatherNow>().unwrap().outside();
        assert_eq!((now.rain, now.clouds), (1.0, 0.75), "{change}");
    }
}

/// Ticks from before a change of the scripts are played again as the scripts of that time saw the world, also if only the
/// scripts of now, or only those of then, name the weather.
#[test]
fn going_back_over_a_change_of_scripts_finds_the_weather_of_that_time() {
    let file = |line: &str| {
        format!("behaviour Probe {{\n    var tick: int = 0;\n    on fixed_tick(dt) {{ this.tick += 1; {line} }}\n}}")
    };
    let [names_it, does_not] = [file("weather.wind = (this.tick % 10) * 0.05;"), file("")];
    for (before, after) in [(&names_it, &does_not), (&does_not, &names_it)] {
        let mut game = Game::new(before, "entity Sky { Environment3D environment { weather: { rain: 0.5 } } }\nentity Probe { Probe probe {} }");
        game.host.record_history(600);
        let run = |game: &mut Game| (0..90).map(|_| { game.step(); game.state() }).collect::<Vec<_>>();
        let first = run(&mut game);
        game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Probe.hor", after.as_str())]).unwrap();
        let second = run(&mut game);
        for tick in [40, 130, 75, 170] {
            game.host.rewind_to_tick(&mut game.world, tick).unwrap();
            let there = if tick <= 90 { &first[tick as usize - 1] } else { &second[tick as usize - 91] };
            assert!(*there == game.state(), "tick {tick} was another one");
        }
        assert_eq!(game.host.take_output(), "");
    }
}

/// The storm that the films use goes through its parts in order, and each run of it is the same.
#[test]
fn a_storm_comes_and_goes_and_is_the_same_each_time() {
    let script = include_str!("../examples/storm/scripts/Storm.hor").replace("namespace Storm;", "");
    let of_a_second = "calm: 1s, gusts: 1s, first_drops: 1s, full_rain: 1s, easing_off: 1s, sun: 1s, share: 0.5";
    let scene = |weather: &str, storm: &str| format!("entity Sky {{ Environment3D environment {{ {weather} }}, Storm probe {{ {storm} }} }}");
    let told = |game: &Game| {
        let now = game.world.resources.get::<WeatherNow>().unwrap();
        let there = now.outside();
        [now.wind(), there.rain, there.clouds, there.temperature]
    };
    let is_over = |game: &Game| matches!(game.field("Sky", "is_over"), Value::Bool(true));
    let run = |scene: &str| {
        let mut game = Game::new(&script, scene);
        game.host.record_history(600);
        let mut states = Vec::new();
        let mut seen = Vec::new();
        let mut parts = Vec::new();
        for tick in 1..=400 {
            game.step();
            states.push(game.state());
            seen.push(told(&game));
            // Each part is where it goes to after half of its second.
            if tick % 60 == 50 && tick < 360 {
                assert!(!is_over(&game));
                parts.push(told(&game));
            }
        }
        assert!(is_over(&game));
        (game, states, seen, parts)
    };
    let whole = scene("", of_a_second);
    let (mut game, states, seen, parts) = run(&whole);
    let expected = [
        [0.12, 0.0, 0.15, 21.0],
        [0.595, 0.0, 0.8, 19.0],
        [0.68, 0.15, 1.0, 16.0],
        [0.85, 1.0, 1.0, 14.0],
        [0.34, 0.15, 0.7, 15.0],
        [0.18, 0.0, 0.1, 18.0],
    ];
    for (part, (is, should)) in parts.iter().zip(&expected).enumerate() {
        assert!(is.iter().zip(should).all(|(is, should)| (is - should).abs() < 1.0e-4), "part {part} is {is:?} and not {should:?}");
    }
    assert_eq!(parts.len(), expected.len());
    // Each world has a number of its own that its state names, so two of them are compared by what everybody sees.
    let (_, _, again, _) = run(&whole);
    let other = seen.iter().zip(&again).position(|(one, other)| one != other);
    assert_eq!(other, None, "the second storm went another way");
    // Into the heaviest rain and on from there.
    game.host.rewind_to_tick(&mut game.world, 200).unwrap();
    for state in &states[200..] {
        game.step();
        assert!(game.state() == *state, "tick {} went another way", game.host.tick());
    }
    assert_eq!(game.host.take_output(), "");

    // One that begins in the rain has it from its first tick on, on ground that is wet already.
    let mut game = Game::new(&script, &scene("weather: { rain: 1 }", &format!("begins: full_rain, easing_off: 0s, {}", "full_rain: 1s, sun: 1s, share: 0.5")));
    (0..2).for_each(|_| game.step());
    let there = game.world.resources.get::<WeatherNow>().unwrap().outside();
    assert_eq!((there.rain, there.wetness, there.puddles), (1.0, 1.0, 1.0));
    (0..110).for_each(|_| game.step());
    assert!(told(&game)[1] == 0.0 && !is_over(&game));
    (0..20).for_each(|_| game.step());
    assert!(is_over(&game));
}

#[test]
fn a_weather_that_is_switched_off_is_none() {
    let mut game = Game::new(
        "behaviour Probe { var dry: float = 0; on fixed_tick(dt) { this.dry = weather.dry_time; weather.dry_time = 40; } }",
        "entity Off { Environment3D environment { enabled: false, weather: { dry_time: 5 } } }
        entity Sky { Environment3D environment { weather: { dry_time: 60 } } }
        entity Probe { Probe probe {} }",
    );
    game.step();
    assert_eq!(game.number("dry"), 60.0);
    let dry_time = |name: &str| game.world.get::<Weather>(game.entity(name)).unwrap().dry_time;
    assert_eq!((dry_time("Off"), dry_time("Sky")), (5.0, 40.0));
}

#[test]
fn a_scene_without_weather_is_calm_and_says_what_is_missing() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    on ready { this.log += $"{weather.rain} {weather.temperature} {weather.wind_at(me.position) == vec3(0, 0, 0)} {weather.reaches(me.position)}"; weather.rain = 1; }
}"#,
        "entity Probe { Probe probe {} }",
    );
    game.step();
    game.step();
    assert_eq!(game.text("log"), "0 15 true true");
    let said = game.host.take_output();
    assert!(said.contains("Environment3D environment { }"), "{said}");
    let mut game = Game::new(
        "behaviour Probe { on fixed_tick(dt) { weather.change(rain: 1, time: 2s); } }",
        "entity Probe { Probe probe {} }",
    );
    let fault = game.host.step(&mut game.world, DT, &TickInput::default()).unwrap_err().to_string();
    assert!(fault.contains("Environment3D environment { }"), "{fault}");
    let mut game = Game::new("behaviour Probe { on fixed_tick(dt) { weather.lightning(); } }", "entity Probe { Probe probe {} }");
    let fault = game.host.step(&mut game.world, DT, &TickInput::default()).unwrap_err().to_string();
    assert!(fault.contains("Environment3D environment { }"), "{fault}");
}

#[test]
fn a_script_asks_the_water_and_the_open_sky() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    on fixed_tick(dt) {
        let deep = water3d.at(vec3(1, -2, 0));
        let over = water3d.at(vec3(1, 1, 0));
        this.log = $"{deep?.entity.name} {deep != null && abs(deep.depth - 2) < 0.01} {over == null}";
        this.log += $" {abs((water3d.surface_height(vec3(1, 7, 0)) ?? 99) - 0) < 0.01} {water3d.surface_height(vec3(50, 0, 0)) == null}";
        this.log += $" {weather.reaches(vec3(1, 1, 0))} {weather.reaches(vec3(30, 1, 0))}";
    }
}"#,
        "entity Probe { Probe probe {} }
        entity Lake { Water3D water { size: (20, 5, 20), waves: 0 } }
        entity Roof { position: (30, 4, 0), Collider3D hull { size: (6, 0.4, 6) } }",
    );
    (0..3).for_each(|_| game.step());
    assert_eq!(game.text("log"), "Lake true true true true true false");
}

#[test]
fn a_script_goes_along_a_path() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    func near(place: vec3?, x: float, y: float, z: float): bool => place != null && distance(place, vec3(x, y, z)) < 0.01;
    on fixed_tick(dt) {
        let way = scene.Way.path;
        this.log = $"{abs(way.length - 20) < 0.01} {this.near(way.position_at(0), 100, 0, 0)} {this.near(way.position_at(5), 105, 0, 0)}";
        this.log += $" {this.near(way.position_at(-3), 100, 0, 0)} {this.near(way.position_at(99), 120, 0, 0)}";
        this.log += $" {abs((way.distance_at(vec3(107, 4, 1)) ?? 99) - 7) < 0.01}";
        let round = scene.Round.path;
        let place = round.position_at(3);
        this.log += $" {place != null && distance(place, round.position_at(3 - round.length) ?? vec3(0, 9, 0)) < 0.05}";
        this.log += $" {scene.Dot.path.length} {scene.Dot.path.position_at(1) == null} {scene.Dot.path.distance_at(vec3(0, 0, 0)) == null}";
    }
}"#,
        // Twice as large, so a metre of the way is half a metre in the scene.
        "entity Probe { Probe probe {} }
        entity Way { position: (100, 0, 0), scale: (2, 2, 2), Path3D path { points: [(0, 0, 0), (10, 0, 0)] } }
        entity Round { Path3D path { points: [(0, 0, 0), (9, 0, 0), (9, 0, 9)], closed: true } }
        entity Dot { Path3D path { points: [(1, 0, 0), (1, 0, 0)] } }",
    );
    (0..3).for_each(|_| game.step());
    assert_eq!(game.text("log"), "true true true true true true true 0 true true");
}

#[test]
fn a_script_is_told_what_things_are_made_of_and_weigh() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    var seen: text = "";
    var weight: float = 0;
    func below(x: float): text {
        let hit = physics3d.raycast(vec3(x, 5, 0), vec3(0, -1, 0), 9);
        return $"{hit?.surface} ";
    }
    on ready { this.log = this.below(20); }
    on fixed_tick(dt) {
        this.seen = this.below(20) + this.below(30) + this.below(40);
        this.seen += $"{scene.Yard.ground.under(scene.Yard.world_position)?.surface}";
        this.weight = me.body.total_mass;
    }
    func on_contact(contact) { if contact.began { this.log += $"{contact.surface} "; } }
}"#,
        "entity Probe { position: (0, 1, 0), Probe probe {}, RigidBody3D body { mass: 12 }, Collider3D hull {} }
        entity Plate { Collider3D hull { size: (8, 0.2, 8), surface: metal } }
        entity Ramp { position: (20, 0, 0), Collider3D hull { size: (4, 0.2, 4), surface: ice } }
        entity Yard { position: (30, 0, 0), Collider3D hull { size: (8, 0.2, 8) }, Terrain3D ground { }, TerrainLayer3D cobbles { paint: base, surface: gravel } }
        entity Something { position: (40, 0, 0), Collider3D hull { size: (4, 0.2, 4) } }",
    );
    (0..60).for_each(|_| game.step());
    assert_eq!(game.text("seen"), "ice gravel null gravel");
    assert!(game.text("log").ends_with("metal "), "{}", game.text("log"));
    assert_eq!(game.number("weight"), 12.0);
}

#[test]
fn a_layer_that_is_not_there_stops_the_script_with_the_names_there_are() {
    let mut game = Game::new(
        "behaviour Probe { on fixed_tick(dt) {
            let hit = physics3d.raycast(me.transform.position, vec3(0.0, -1.0, 0.0), 9.0, \"wrold\");
        } }",
        "entity Probe { Probe probe {} }",
    );
    let fault = game.host.step(&mut game.world, DT, &TickInput::default()).unwrap_err().to_string();
    assert!(fault.contains("'wrold'") && fault.contains("world, actors, camera_blockers"), "{fault}");
}

/// Twelve scripts look at a crate that each of them moves. All see it where the last step left it.
#[test]
fn script_order_does_not_change_queries() {
    let mut scene = String::from(FLOOR);
    for index in 0..12 {
        let _ = writeln!(scene, "entity P{index} {{ position: ({index}, 9, 0), Probe probe {{}} }}");
    }
    scene.push_str("entity Crate { position: (0, 1, 0), RigidBody3D body { kind: kinematic }, Collider3D hull { layer: actors } }");
    let mut game = Game::new(
        "behaviour Probe { var seen: vec3 = vec3(0.0, 0.0, 0.0); on fixed_tick(dt) {
            let hit = physics3d.raycast(vec3(-20.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), 40.0, \"actors\");
            if (hit != null) this.seen = hit.point;
            let crate_ = scene.Crate.transform;
            crate_.position = crate_.position + vec3(0.1, 0.0, 0.0);
        } }",
        &scene,
    );
    let mut last = None;
    for _ in 0..5 {
        game.step();
        let seen: Vec<_> = (0..12).map(|index| game.field(&format!("P{index}"), "seen")).collect();
        assert!(seen.iter().all(|point| *point == seen[0]), "{seen:?}");
        assert_ne!(last.replace(seen[0].clone()), Some(seen[0].clone()), "the crate moves between ticks");
    }
}

#[test]
fn contacts_name_the_entity_on_the_other_side() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    var up: float = 0.0;
    func on_contact(contact: dynamic) {
        this.log = this.log + (contact.began ? "+" : "-") + contact.entity.name + (contact.sensor ? "* " : " ");
        if (contact.began && !contact.sensor) this.up = contact.normal.y;
    }
}"#,
        &format!(
            "{FLOOR}
            entity Probe {{ position: (0, 4, 0), Probe probe {{}}, RigidBody3D body {{}}, Collider3D hull {{}} }}
            entity Zone {{ position: (0, 2.4, 0), Collider3D zone {{ sensor: true, size: (2, 0.2, 2) }} }}"
        ),
    );
    for _ in 0..90 {
        game.step();
    }
    assert_eq!(game.text("log"), "+Zone* -Zone* +Floor ");
    assert!(game.number("up") > 0.99, "away from the floor: {}", game.number("up"));
}

#[test]
fn what_falls_into_a_lake_is_told_so() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    var speed: float = 0.0;
    var high: float = 0.0;
    func on_water(touch: dynamic) {
        this.log = this.log + (touch.began ? "+" : "-") + (touch.entity == null ? "nothing" : touch.entity.name) + " ";
        if (touch.began) { this.speed = touch.speed; this.high = touch.point.y; }
    }
}"#,
        "entity Lake { position: (0, 1, 0), Water3D water { size: (20, 4, 20), waves: 0 } }
        entity Probe { position: (0, 4, 0), Probe probe {}, RigidBody3D body {}, Collider3D hull { size: (1, 0.4, 1), surface: wood } }",
    );
    for _ in 0..240 {
        game.step();
    }
    assert_eq!(game.text("log"), "+Lake ");
    // It fell 2.8 m.
    assert!((game.number("speed") - 7.4).abs() < 0.3 && (game.number("high") - 1.0).abs() < 0.001);
    let lake = game.entity("Lake");
    game.world.entity_mut(lake).unwrap().enabled = false;
    for _ in 0..30 {
        game.step();
    }
    assert_eq!(game.text("log"), "+Lake -Lake ");
}

/// The light is still the number the script wrote when the tween begins, and four numbers from then on.
#[test]
fn a_tween_that_a_contact_begins_goes_on_from_what_the_script_set() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var since: int = 0;
    func on_contact(contact: dynamic) {
        if this.since > 0 { return; }
        this.since = 1;
        me.glow.color = 0xff0000;
        me.glow.intensity = 0.0;
        tween(me.glow.color, to: 0x00ff00, time: 1s);
        tween(me.glow.intensity, to: 100.0, time: 1s);
    }
    on fixed_tick(dt) { if this.since > 0 { this.since += 1; } }
}"#,
        &format!(
            "{FLOOR}
            entity Probe {{ position: (0, 1, 0), Probe probe {{}}, RigidBody3D body {{}}, Collider3D hull {{}}, OmniLight3D glow {{}} }}"
        ),
    );
    let light = |game: &Game| {
        let light = game.world.get::<OmniLight3D>(game.entity("Probe")).unwrap();
        (light.color, light.intensity)
    };
    // The script is there from the first tick on.
    game.step();
    let mut ticks = 0;
    while game.number("since") < f64::from((0.5 / DT).round()) {
        game.step();
        ticks += 1;
        assert!(ticks < 300, "it never touched the floor");
    }
    let (color, intensity) = light(&game);
    assert!((30.0..70.0).contains(&intensity), "{intensity}");
    assert!(color.r > 0.1 && color.r < 0.9 && color.g > 0.1 && color.g < 0.9, "{color:?}");
    for _ in 0..(0.6 / DT) as usize {
        game.step();
    }
    let (color, intensity) = light(&game);
    assert_eq!((color.r, color.g, intensity), (0.0, 1.0, 100.0));
}

#[test]
fn what_physics_finds_wrong_is_printed_once() {
    let mut game = Game::new(
        "behaviour Probe { on fixed_tick(dt) {} }",
        "entity Probe { Probe probe {} }
        entity Statue { PrototypeBlock3D block { size: (0, 1, 1) } }",
    );
    for _ in 0..4 {
        game.step();
    }
    let output = game.host.take_output();
    assert!(output.contains("Statue"), "{output:?}");
    assert_eq!(output.lines().count(), 1, "{output:?}");
}

#[test]
fn a_property_the_registry_refuses_is_printed_and_keeps_its_value() {
    let mut game = Game::new(
        "behaviour Probe { on fixed_tick(dt) { scene.Crate.hull.mask = \"wrold\"; me.position = vec3(0.0/0.0, 0.0, 0.0); } }",
        "entity Probe { position: (1, 2, 3), Probe probe {} } entity Crate { Collider3D hull { mask: actors } }",
    );
    for _ in 0..3 {
        game.step();
    }
    let output = game.host.take_output();
    assert!(output.contains("'wrold'") && output.contains("isn't finite"), "{output}");
    assert_eq!(output.lines().count(), 2, "{output}");
    assert_eq!(game.at("Probe"), Vec3::new(1.0, 2.0, 3.0));
}

#[test]
fn enum_parameter_accepts_a_bare_case() {
    const SCRIPT: &str = "enum CameraMode { third_person, first_person }
behaviour Probe(mode: CameraMode = third_person) {
    var seen: text = \"\";
    on ready { this.seen = this.mode == CameraMode.first_person ? \"first\" : \"third\"; }
}";
    for (written, seen) in [("", "third"), ("mode: first_person", "first")] {
        let mut game = Game::new(SCRIPT, &format!("entity Probe {{ Probe probe {{ {written} }} }}"));
        game.step();
        assert_eq!(game.text("seen"), seen, "{written}");
    }
}

#[test]
fn the_case_of_an_enum_in_quotes_is_refused() {
    const SCRIPT: &str = "enum Mood { calm, angry }
behaviour Probe(mood: Mood = calm, title: text = \"\", moods: list<text> = []) {
    var seen: text = \"\";
    on ready { this.seen = $\"{mood == Mood.angry} {title}\"; }
}";
    let load = |scene: &str| {
        let mut files = Files::scene(SCRIPT, scene);
        let base = br#"prefab 3d entity Base { Probe probe { mood: "angry", title: "calm" } }"#;
        files.0.insert("prefabs/base.prefab.hor".into(), base.to_vec());
        let assets = files.assets("scenes/Main.scene.hor");
        let mut host = GameplayHost::for_project(files.project(), Some(assets.clone())).unwrap();
        let mut world = World::new();
        world.resources.insert(assets.clone());
        let scene = assets.scene_spec("scenes/Main.scene.hor").unwrap();
        let failures = scene.apply_with(&mut world, host.registry(), Some(&assets)).failures;
        host.step(&mut world, DT, &TickInput::default()).unwrap_or_else(|fault| panic!("{fault}"));
        let seen = host.script_field(world.find("P").unwrap(), "probe", "seen").unwrap();
        (failures, seen.as_str().unwrap().to_owned())
    };
    for (scene, wrong, seen) in [
        (r#"entity P { Probe probe { mood: angry, title: "angry" } }"#, 0, "true angry"),
        (r#"entity P { Probe probe { mood: "angry", title: "angry" } }"#, 1, "false angry"),
        ("entity P: prefabs.base {}", 1, "false calm"),
        ("entity P: prefabs.base { probe.mood: angry }", 0, "true calm"),
        ("entity P: prefabs.base { Probe probe { mood: angry } }", 0, "true calm"),
        (r#"entity P: prefabs.base { probe.mood: "calm" }"#, 1, "false calm"),
    ] {
        let (failures, text) = load(scene);
        assert_eq!((failures.len(), text.as_str()), (wrong, seen), "{scene} {failures:?}");
        assert!(failures.iter().all(|(_, field, error)| field == "Probe.mood" && error.contains("have no quotes")));
    }
}

#[test]
fn a_field_that_a_script_does_not_have_is_reported() {
    let files = Files::scene(
        "behaviour Probe(speed: f32 = 1.0) { var seen: f32 = 0.0; on ready { this.seen = speed; } }",
        "entity Probe { Probe probe { Speed: 4, sped: 5 } }",
    );
    let mut host = GameplayHost::for_project(files.project(), None).unwrap();
    let scene = SceneSpec::parse(std::str::from_utf8(&files.0["scenes/Main.scene.hor"]).unwrap()).unwrap();
    let mut world = World::new();
    let report = scene.apply(&mut world, host.registry());
    assert_eq!(report.unknown_properties, ["Probe: Probe.Speed", "Probe: Probe.sped"]);
    host.step(&mut world, DT, &TickInput::default()).unwrap_or_else(|fault| panic!("{fault}"));
    let seen = host.script_field(world.find("Probe").unwrap(), "probe", "seen");
    assert_eq!(seen.and_then(|seen| seen.as_f64()), Some(1.0));
}

#[test]
fn a_prefab_is_spawned_at_a_point_and_moves_with_its_parent() {
    let mut files = Files::scene(
        "behaviour Probe { var left: int = 1; on fixed_tick(dt) {
            if (this.left > 0) { this.left -= 1; spawn(prefabs.shot, at: nodes.Muzzle.world_position); }
        } }",
        "entity Probe { position: (1, 2, 3), rotation: (0, 90, 0), Probe probe {}, entity Muzzle { position: (0, 0, -2) } }",
    );
    files.0.insert("prefabs/shot.prefab.hor".into(), b"prefab 3d\nentity Shot { Camera3D eye { fov: 33deg } }".to_vec());
    let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
    game.step();
    let shot = game.entity("Shot");
    assert_eq!(game.world.get::<Camera3D>(shot).unwrap().fov, 33.0);
    // Turned by a quarter to the left, ahead is -X.
    assert!(game.at("Shot").distance(Vec3::new(-1.0, 2.0, 3.0)) < 1e-5, "{}", game.at("Shot"));
}

#[test]
fn transforms_read_and_write_under_all_their_names() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var turn: vec3 = vec3(0.0, 0.0, 0.0);
    var ahead: vec3 = vec3(0.0, 0.0, 0.0);
    on ready {
        me.transform.position = vec3(1.0, 0.0, 0.0);
        nodes.A.position = vec3(0.0, 2.0, 0.0);
        nodes.A.rotation = vec3(0.0, 370.0, 0.0);
        nodes.B.pose.position = vec3(0.0, 3.0, 0.0);
        nodes.B.transform.orientation = quat.from_euler(0deg, 90deg, 0deg);
        nodes.C.world_position = vec3(5.0, 5.0, 5.0);
        nodes.C.scale = vec3(2.0, 2.0, 2.0);
    }
    on tick(dt) { this.turn = nodes.A.transform.rotation; this.ahead = nodes.B.transform.forward; }
}"#,
        "entity Probe { rotation: (0, 90, 0), Probe probe {}, entity A {}, entity B {}, entity C {} }",
    );
    game.step();
    game.step();
    let near = |name: &str, at: [f32; 3]| {
        let found = game.at(name);
        assert!(found.distance(at.into()) < 1e-5, "{name} is at {found}");
    };
    near("Probe", [1.0, 0.0, 0.0]);
    near("A", [1.0, 2.0, 0.0]);
    near("B", [1.0, 3.0, 0.0]);
    near("C", [5.0, 5.0, 5.0]);
    // The angles a script wrote are the ones it reads.
    assert_eq!(game.field("Probe", "turn"), Value::Vector(vec![0.0, 370.0, 0.0]));
    let Value::Vector(ahead) = game.field("Probe", "ahead") else { panic!() };
    assert!((ahead[0] + 1.0).abs() < 1e-5, "{ahead:?}");
    assert_eq!(game.world.entity(game.entity("C")).unwrap().transform3d().unwrap().scale, Vec3::splat(2.0));
}

/// `me.position.x += 1` and lines like it change one number and leave the others alone. `me.transform.position` and
/// `me.pose.position` are the same place, so what is set under one name joins what is set under another.
#[test]
fn one_part_of_a_place_can_be_changed() {
    let mut game = Game::new(
        r#"behaviour Probe {
    on ready {
        me.position.y += 2;
        me.position.z = 5;
        nodes.C.transform.position.z = 5;
        nodes.C.position.x += 1;
        nodes.C.pose.position.y = 7;
        nodes.C.scale.x = 2;
        nodes.C.transform.scale.y = 3;
        nodes.A.rotation.y = 90;
        nodes.A.position.x -= 1;
        nodes.B.world_position.y += 1;
        nodes.B.scale.x *= 3;
    }
    on fixed_tick(dt) { me.position.x += 1; }
}"#,
        "entity Probe { position: (1, 1, 1), Probe probe {}, entity A { position: (4, 0, 0) }, entity B {}, entity C { position: (1, 2, 3) } }",
    );
    game.step();
    game.step();
    let near = |name: &str, at: [f32; 3]| {
        let found = game.at(name);
        assert!(found.distance(at.into()) < 1e-5, "{name} is at {found}");
    };
    near("Probe", [3.0, 3.0, 5.0]);
    near("A", [6.0, 3.0, 5.0]);
    let of = |name: &str| *game.world.entity(game.entity(name)).unwrap().transform3d().unwrap();
    assert_eq!(of("A").position, Vec3::new(3.0, 0.0, 0.0));
    assert_eq!(of("B").scale, Vec3::new(3.0, 1.0, 1.0));
    assert_eq!(of("C").position, Vec3::new(2.0, 7.0, 5.0));
    assert_eq!(of("C").scale, Vec3::new(2.0, 3.0, 1.0));
}

/// The host leaves out what neither a script nor the world touched. What either did is never left out.
#[test]
fn scripts_and_the_world_see_what_the_other_changed() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var place = null;
    var fov: f32 = 0.0;
    var at: vec3 = vec3(0.0, 0.0, 0.0);
    on fixed_tick(dt) {
        this.tick += 1;
        this.fov = scene.Eye.eye.fov / 1deg;
        this.at = scene.Other.position;
        if (this.tick == 2) { this.place = [1.0, 2.0, 3.0]; scene.Eye.position = this.place; }
        // The view has a vector of its own since.
        if (this.tick == 4) this.place[0] = 7.0;
        if (this.tick == 5) scene.Eye.eye.fov = 50deg;
        if (this.tick == 7) scene.Eye.eye.fov = scene.Eye.eye.fov;
        if (this.tick == 9) { scene.Eye.eye.fov = 10deg; scene.Eye.eye.fov = 30deg; }
        if (this.tick == 9) { scene.Other.position = vec3(0.0, 0.0, 0.0); scene.Other.position = this.at; }
        if (this.tick == 10) scene.Other.position = this.at + vec3(1.0, 0.0, 0.0);
        if (this.tick == 12) scene.Other.enabled = false;
    }
}"#,
        "entity Probe { Probe probe {} }
        entity Eye { Camera3D eye { fov: 40deg } } entity Other { position: (0, 1, 0) }",
    );
    let (eye, other) = (game.entity("Eye"), game.entity("Other"));
    let mut seen = Vec::new();
    for tick in 1..=13 {
        // What the engine or another system does between two ticks.
        match tick {
            7 => game.world.get_mut::<Camera3D>(eye).unwrap().fov = 20.0,
            8 => game.world.get_mut::<Camera3D>(eye).unwrap().fov = 30.0,
            _ => {}
        }
        if matches!(tick, 6 | 9 | 11) {
            game.world.entity_mut(other).unwrap().transform3d_mut().unwrap().position.y += 1.0;
        }
        game.step();
        let Value::Vector(at) = game.field("Probe", "at") else { panic!() };
        seen.push((
            game.number("fov"),
            game.world.get::<Camera3D>(eye).unwrap().fov,
            game.at("Eye").x,
            [at[0], at[1]],
            <[f32; 2]>::from(game.at("Other").truncate()),
        ));
        assert_eq!(game.world.hierarchy_enabled(other), tick < 12);
    }
    assert_eq!(
        seen,
        [
            (40.0, 40.0, 0.0, [0.0, 1.0], [0.0, 1.0]),
            (40.0, 40.0, 1.0, [0.0, 1.0], [0.0, 1.0]),
            (40.0, 40.0, 1.0, [0.0, 1.0], [0.0, 1.0]),
            (40.0, 40.0, 1.0, [0.0, 1.0], [0.0, 1.0]),
            (40.0, 50.0, 1.0, [0.0, 1.0], [0.0, 1.0]),
            (50.0, 50.0, 1.0, [0.0, 2.0], [0.0, 2.0]),
            (20.0, 20.0, 1.0, [0.0, 2.0], [0.0, 2.0]),
            (30.0, 30.0, 1.0, [0.0, 2.0], [0.0, 2.0]),
            (30.0, 30.0, 1.0, [0.0, 3.0], [0.0, 3.0]),
            (30.0, 30.0, 1.0, [0.0, 3.0], [1.0, 3.0]),
            (30.0, 30.0, 1.0, [1.0, 4.0], [1.0, 4.0]),
            (30.0, 30.0, 1.0, [1.0, 4.0], [1.0, 4.0]),
            (30.0, 30.0, 1.0, [1.0, 4.0], [1.0, 4.0]),
        ]
    );
}

#[test]
fn a_script_pushes_bodies_plays_sounds_and_takes_the_mouse() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if (this.tick == 1) {
            input.capture_mouse(true);
            scene.Ball.body.apply_impulse(vec3(6.0, 0.0, 0.0));
            scene.Ball.body.apply_impulse(vec3(0.0, 0.0, 2.0), scene.Ball.transform.position);
            scene.Horn.sound.play();
        }
        if (this.tick == 2) scene.Horn.sound.stop();
    }
}"#,
        "settings { gravity: (0, 0, 0) }
        entity Probe { Probe probe {} }
        entity Ball { position: (0, 5, 0), RigidBody3D body { mass: 2 }, Collider3D hull { shape: sphere } }
        entity Horn { AudioSource3D sound { audio: \"a.ogg\" } }",
    );
    game.step();
    let horn = game.entity("Horn");
    assert_eq!(game.host.take_sounds(), [SoundRequest::Play(horn)]);
    assert_eq!(game.host.take_mouse_capture(), Some(true));
    game.step();
    assert_eq!(game.host.take_sounds(), [SoundRequest::Stop(horn)]);
    assert_eq!(game.host.take_mouse_capture(), None);
    game.step();
    let velocity = game.world.get::<RigidBody3D>(game.entity("Ball")).unwrap().velocity;
    assert!(velocity.distance(Vec3::new(3.0, 0.0, 1.0)) < 1e-4, "{velocity}");
}

/// The model of a character is an entity of its own below the one with the script.
const ACTOR: &str = "entity Probe {
    Probe probe {},
    entity Model { Animator3D animator { clip: \"Idle\" } },
}";

/// The clips of a model, a second each.
fn clips() -> Rig {
    let clip = |name: &str| Clip { name: name.into(), seconds: 1.0, tracks: vec![] };
    Rig { clips: ["Attack", "Idle"].map(clip).into(), ..Default::default() }
}

fn animator(game: &Game) -> Animator3D {
    game.world.get::<Animator3D>(game.entity("Model")).unwrap().clone()
}

#[test]
fn a_script_plays_animations() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var seen: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        let animator = nodes.Model.animator;
        if this.tick == 3 {
            animator.play("Run", 250ms);
            this.seen = $"{animator.clip} {animator.time} {animator.playing}";
        }
        if this.tick == 6 { animator.play("Jump"); animator.speed = 2.0; }
        if this.tick == 8 { animator.time = 0.5; }
        if this.tick == 9 { animator.stop(); }
        if this.tick == 10 { animator.playing = true; animator.clip = "Wave"; }
        if this.tick == 11 { this.seen = $"{animator.clip} {animator.playing}"; }
    }
}"#,
        ACTOR,
    );
    let steps = |game: &mut Game, n: usize| (0..n).for_each(|_| game.step());
    let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-4, "{a} and not {b}");
    steps(&mut game, 2);
    let now = animator(&game);
    assert_eq!(now.clip, "Idle");
    near(now.time(), 2.0 * DT);
    steps(&mut game, 1);
    let now = animator(&game);
    assert_eq!(now.clip, "Run");
    near(now.time(), DT);
    assert_eq!(game.text("seen"), "Run 0 true");
    // It is started once, and the script sees how it goes on.
    steps(&mut game, 2);
    near(animator(&game).time(), 3.0 * DT);
    steps(&mut game, 1);
    let now = animator(&game);
    assert_eq!((now.clip.as_str(), now.speed), ("Jump", 2.0));
    steps(&mut game, 2);
    near(animator(&game).time(), 0.5 + 2.0 * DT);
    steps(&mut game, 1);
    assert!(!animator(&game).playing);
    near(animator(&game).time(), 0.5 + 2.0 * DT);
    steps(&mut game, 2);
    let now = animator(&game);
    assert_eq!((now.clip.as_str(), now.playing), ("Wave", true));
    assert_eq!(game.text("seen"), "Wave true");
    assert_eq!(game.host.take_output(), "");
}

#[test]
fn an_animation_that_is_asked_for_in_each_tick_goes_on() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        let animator = nodes.Model.animator;
        animator.play("Run", 100ms);
        if this.tick == 20 { animator.time = 0; }
    }
}"#,
        ACTOR,
    );
    (0..19).for_each(|_| game.step());
    assert!((animator(&game).time() - 19.0 * DT).abs() < 1e-4, "{}", animator(&game).time());
    game.step();
    assert!((animator(&game).time() - DT).abs() < 1e-4, "it begins anew: {}", animator(&game).time());
    (0..5).for_each(|_| game.step());
    assert!((animator(&game).time() - 6.0 * DT).abs() < 1e-4, "{}", animator(&game).time());
}

#[test]
fn an_emitter_throws_what_a_script_says_and_again_after_going_back() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 3 { me.sparks.burst(20); me.sparks.burst(5); }
    }
}"#,
        "entity Probe { Probe probe {}, ParticleEmitter3D sparks { rate: 0, burst_at_start: 7 } }",
    );
    let thrown = |game: &Game| game.world.get::<ParticleEmitter3D>(game.entity("Probe")).unwrap().thrown();
    game.host.record_history(60);
    (0..2).for_each(|_| game.step());
    assert_eq!(thrown(&game), 7);
    (0..4).for_each(|_| game.step());
    assert_eq!(thrown(&game), 32);
    game.host.rewind_to_tick(&mut game.world, 1).unwrap();
    assert_eq!(thrown(&game), 7);
    (0..5).for_each(|_| game.step());
    assert_eq!(thrown(&game), 32);
}

#[test]
fn a_burst_that_is_far_too_large_has_a_limit() {
    let mut game = Game::new(
        "behaviour Probe { var tick: int = 0; on fixed_tick(dt) { this.tick += 1; if this.tick <= 2 { me.sparks.burst(1e12); } else { me.sparks.burst(-5); } } }",
        "entity Probe { Probe probe {}, ParticleEmitter3D sparks { rate: 0 } }",
    );
    (0..4).for_each(|_| game.step());
    // Two of them, and none is taken back.
    let thrown = game.world.get::<ParticleEmitter3D>(game.entity("Probe")).unwrap().thrown();
    assert_eq!(thrown, 200_000);
}

/// A floor with a wall across most of it, and somebody who walks.
const WALLED: &str = "
entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (24, 1, 24) } }
entity Wall { position: (0, 1.5, 2), PrototypeBlock3D block { size: (1, 3, 20) } }
entity Ground { position: (0, 2, 0), NavMesh3D nav_mesh { size: (24, 8, 24) } }
entity Probe {
    position: (-4, 0, 4),
    CharacterBody3D body {},
    Collider3D hull { shape: capsule, radius: 0.35, height: 1.8, offset: (0, 0.9, 0) },
    NavMeshAgent3D agent {},
    Probe probe {},
}";

#[test]
fn a_script_sends_a_figure_somewhere_and_waits_for_it() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    var states: text = "";
    on ready {
        let there = await me.agent.move_to(vec3(4.0, 0.0, 4.0), within: 0.5);
        this.log += $"{there} {me.agent.state == "standing"} {me.agent.goal == null} ";
        // The second one takes over, and who waited for the first one goes on.
        this.first();
        let second = await me.agent.move_to(vec3(4.0, 0.0, 8.0));
        this.log += $"{second} ";
        let up = await me.agent.move_to(vec3(4.0, 0.0, 90.0));
        this.log += $"{up} {me.agent.state == "stuck"} ";
        let last = me.agent.move_to(vec3(-4.0, 0.0, 4.0));
        await 500ms;
        last.stop();
        await 500ms;
        this.log += $"{me.agent.state == "standing"} {me.agent.goal == null}";
    }
    async func first() {
        let there = await me.agent.move_to(vec3(9.0, 0.0, 9.0));
        this.log += $"first {there} ";
    }
    func on_navigation(state: text) { this.states += $"{state} "; }
}"#,
        WALLED,
    );
    for _ in 0..1500 {
        game.step();
    }
    assert_eq!(game.text("log"), "true true true first false true false true true true");
    assert_eq!(game.text("states"), "moving standing moving standing stuck moving standing ");
}

#[test]
fn a_script_sends_a_figure_along_a_path() {
    let round = "entity Round { position: (-8, 0, 0), Path3D path { points: [(0, 0, 4), (0, 0, -4), (4, 0, -4)] } }";
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    on ready {
        let there = await me.agent.follow(scene.Round.path);
        let last = me.position;
        this.log += $"{there} {abs(last.x + 4.0) < 0.5 && abs(last.z + 4.0) < 0.5} ";
        let round = me.agent.follow(scene.Round.path, repeat: true);
        await 8s;
        this.log += $"{me.agent.state == "moving"} ";
        me.agent.stop();
        this.log += $"{await round}";
    }
}"#,
        &format!("{WALLED}\n{round}"),
    );
    for _ in 0..1200 {
        game.step();
    }
    assert_eq!(game.text("log"), "true true true false");
}

#[test]
fn a_script_asks_a_nav_mesh_for_a_path_and_a_place() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    on ready {
        // The ground is there after the first tick.
        await 100ms;
        let ground = scene.Ground.nav_mesh;
        let path = await ground.path(me.position, to: vec3(4.0, 0.0, 4.0));
        let last = path[^1];
        this.log += $"{path.length > 1} {path.any(place => place.z < -7.0)} {abs(last.x - 4.0) < 0.3 && abs(last.z - 4.0) < 0.3} ";
        this.log += $"{await ground.path(me.position, to: vec3(90.0, 0.0, 0.0)) == null} ";
        let near = ground.nearest(vec3(-0.4, 0.0, 4.0), within: 2.0);
        this.log += $"{near.x < -0.7} {ground.nearest(vec3(90.0, 0.0, 0.0), within: 2.0) == null}";
    }
}"#,
        WALLED,
    );
    for _ in 0..60 {
        game.step();
    }
    assert_eq!(game.text("log"), "true true true true true true");
}

#[test]
fn a_walk_goes_on_the_same_way_after_going_back() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var there: text = "";
    on ready { this.there = $"{await me.agent.move_to(vec3(4.0, 0.0, 4.0))}"; }
}"#,
        WALLED,
    );
    game.host.record_history(800);
    let mut places = Vec::new();
    for _ in 0..700 {
        game.step();
        places.push(game.at("Probe").to_array().map(f32::to_bits));
    }
    assert_eq!(game.text("there"), "true");
    game.host.rewind_to_tick(&mut game.world, 200).unwrap();
    assert_eq!(game.text("there"), "");
    for (tick, place) in places.iter().enumerate().skip(200) {
        game.step();
        assert_eq!(game.at("Probe").to_array().map(f32::to_bits), *place, "tick {tick}");
    }
    assert_eq!(game.text("there"), "true");
}

/// A body, a neck and a head, with something to see around each.
fn doll() -> Rig {
    let mut rig = Rig::default();
    for (at, name) in ["Hips", "Spine", "Head"].into_iter().enumerate() {
        let up = Vec3::Y * 0.5;
        let rest = Placement { translation: up, ..Placement::IDENTITY };
        rig.joints.push(Joint { name: name.into(), parent: at.checked_sub(1).map(|at| at as u32), rest });
        let bind = Affine3A::from_translation(-up * (at + 1) as f32);
        let low = up * (at + 1) as f32 - Vec3::new(0.1, 0.0, 0.1);
        rig.bones.push(Bone { joint: at as u32, bind, low, high: low + Vec3::new(0.2, 0.5, 0.2) });
    }
    rig
}

/// It goes on in the middle of an order after going back in time too, and an order that is cancelled or taken over ends.
#[test]
fn a_script_orders_somebody_to_walk_and_waits_for_it() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    var x: float = 0;
    on ready {
        let walks = nodes.Guard.locomotion;
        let there = await walks.walk_to(vec3(1.5, 0, 0));
        this.log += $"there {there} ";
        let turned = await walks.turn_to(vec3(1.5, 0, 5), time: 500ms);
        this.log += $"turned {turned} ";
        let first = walks.run_to(vec3(9, 0, 0));
        await 10fr;
        walks.stop();
        this.log += $"stopped {await first} ";
        let second = walks.walk_to(vec3(-9, 0, 0));
        await 10fr;
        second.stop();
        await 60fr;
        this.x = nodes.Guard.world_position.x;
        this.log += $"{walks.state} ";
        this.log += $"{await walks.fall()}";
    }
    on fixed_tick(dt) { this.tick += 1; }
}"#,
        "entity Probe { Probe probe {}, entity Guard {
            CharacterBody3D body {}, Collider3D hull { shape: capsule, radius: 0.3, height: 1.8, offset: (0, 0.9, 0) },
            Locomotion3D locomotion {},
         } }
         entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (30, 1, 30) } }",
    );
    game.host.record_history(400);
    let mut states = Vec::new();
    for _ in 0..300 {
        game.step();
        states.push(game.state());
    }
    // There is no model, so nothing of it can fall.
    assert_eq!(game.text("log"), "there true turned true stopped false standing false");
    assert!(game.number("x") > 1.4 && game.number("x") < 3.5, "it stands at {}", game.number("x"));
    for back in [30, 90, 130] {
        game.host.rewind_to_tick(&mut game.world, back).unwrap();
        for state in &states[back as usize..] {
            game.step();
            assert!(game.state() == *state, "from tick {back} on, tick {} went another way", game.host.tick());
        }
    }
}

/// An order takes an entity as well as a place, follows it, and ends with it. `on_locomotion` says what the figure does.
#[test]
fn a_script_orders_somebody_to_walk_to_another_entity() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var log: text = "";
    var told: text = "";
    on ready {
        let walks = nodes.Guard.locomotion;
        let first = walks.walk_to(nodes.Lamp, facing: nodes.Lamp, within: 0.3);
        await 5fr;
        nodes.Lamp.position = vec3(-1, 0, 1);
        this.log += $"there {await first} ";
        await 30fr;
        let second = walks.run_to(nodes.Lamp, within: 0.1);
        nodes.Lamp.position = vec3(-9, 0, 1);
        await 10fr;
        destroy(nodes.Lamp);
        this.log += $"gone {await second}";
    }
    func on_locomotion(state) {
        this.told += $"{state} ";
        if state == down { this.told += "never"; }
    }
}"#,
        "entity Probe { Probe probe {}, entity Guard {
            CharacterBody3D body {}, Collider3D hull { shape: capsule, radius: 0.3, height: 1.8, offset: (0, 0.9, 0) },
            Locomotion3D locomotion {},
         }, entity Lamp { position: (1, 0, 1) } }
         entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (30, 1, 30) } }",
    );
    (0..300).for_each(|_| game.step());
    assert_eq!(game.text("log"), "there true gone false");
    assert_eq!(game.text("told"), "moving standing moving standing ");
}

#[test]
fn a_script_lets_a_figure_fall_and_get_up() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var seen: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        let ragdoll = nodes.Model.ragdoll;
        if this.tick == 5 { ragdoll.active = true; ragdoll.apply_impulse(vec3(0.0, 0.0, 40.0)); }
        if ragdoll.state == lying && this.seen == "" { this.seen = $"{ragdoll.face_up}"; ragdoll.active = false; }
        if this.tick == 500 { this.seen += $" {ragdoll.state != up} {ragdoll.active}"; }
    }
    var told: text = "";
    var stood: int = 0;
    func on_ragdoll(state) {
        this.told += $"{state} {state == nodes.Model.ragdoll.state} ";
        if state == up { this.stood += 1; }
    }
}"#,
        "entity Probe { Probe probe {}, entity Model {
            Mesh3D mesh { asset: \"assets/models/doll.glb\" }, Animator3D animator {}, Ragdoll3D ragdoll { fade: 0.2 },
         } }
         entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (30, 1, 30) } }",
    );
    provide_rig(&mut game.world, &AssetPath::new("assets/models/doll.glb"), Some(&Arc::new(doll())));
    let head = |game: &Game| {
        let (rig, mut made) = (doll(), Poses::default());
        animator(game).pose(&rig, 1.0, &mut made);
        Vec3::from(rig.joints_of(&made.pose)[2].translation)
    };
    (0..4).for_each(|_| game.step());
    assert!(head(&game).abs_diff_eq(Vec3::Y * 1.5, 1e-4), "{}", head(&game));
    (0..80).for_each(|_| game.step());
    // Nobody said where the push hits, so all of it went the same way, and it lies with its head to where it was pushed.
    assert!(head(&game).y < 0.2 && head(&game).z > 0.8, "it lies where it fell: {}", head(&game));
    (0..420).for_each(|_| game.step());
    assert!(game.text("seen").ends_with(" false false"), "{}", game.text("seen"));
    // Once each, from the entity above the model, and without clips for it nobody is told that it gets up.
    assert_eq!(game.text("told"), "falling true lying true up true ");
    assert_eq!(game.number("stood"), 1.0);
    assert!(head(&game).abs_diff_eq(Vec3::Y * 1.5, 1e-4), "{}", head(&game));
    assert_eq!(game.host.take_output(), "");
}

#[test]
fn the_end_of_an_animation_is_told_once_and_again_after_going_back() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on ready { nodes.Model.animator.loop = false; nodes.Model.animator.play("Attack"); }
    on fixed_tick(dt) { this.tick += 1; }
    func on_finished(clip: text) {
        this.log += $"{clip}@{this.tick} ";
        nodes.Model.animator.play("Idle", 100ms);
    }
}
behaviour Other { var log: text = ""; func on_finished(clip: text) { this.log += clip; } }"#,
        "entity Probe {
            Probe probe {},
            entity Model { Animator3D animator {}, Mesh3D mesh { asset: \"assets/models/hero.glb\" } },
         }
         entity Far { Other probe {} }",
    );
    provide_rig(&mut game.world, &AssetPath::new("assets/models/hero.glb"), Some(&Arc::new(clips())));
    game.host.record_history(200);
    let run = |game: &mut Game, n: usize| (0..n).for_each(|_| game.step());
    run(&mut game, 90);
    let first = game.text("log");
    assert_eq!(first.matches("Attack@").count(), 1, "{first}");
    assert!(!first.contains("Idle"), "{first}");
    run(&mut game, 60);
    assert_eq!(game.text("log").matches("Idle@").count(), 1);
    let log = game.text("log");
    game.host.rewind_to_tick(&mut game.world, 30).unwrap();
    assert_eq!(game.text("log"), "");
    run(&mut game, 120);
    assert_eq!(game.text("log"), log);
    // The end is told in the tick after it, so going back to right there must neither lose it nor tell it twice.
    let ends: Vec<u64> = log.split_whitespace().map(|told| told.split_once('@').unwrap().1.parse().unwrap()).collect();
    for back in ends.iter().flat_map(|end| end - 2..=end + 2).filter(|&back| back < 150) {
        game.host.rewind_to_tick(&mut game.world, back).unwrap();
        run(&mut game, (150 - back) as usize);
        assert_eq!(game.text("log"), log, "from tick {back}");
    }
    assert_eq!(game.host.script_field(game.entity("Far"), "probe", "log"), Some(Value::String(String::new())));
}

/// A script waits for a moment of a clip that has a name, and learns when none can come any more.
#[test]
fn a_script_waits_for_a_moment_of_a_clip() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var heard: int = 0;
    var log: text = "";
    var told: text = "";
    on ready {
        let animator = nodes.Model.animator;
        animator.loop = false;
        animator.play("Attack");
        this.log += $"hit {await animator.animation_event("hit")} {this.heard == this.tick} ";
        // It is past it now, and it doesn't begin again.
        this.log += $"again {await animator.animation_event("hit")} ";
        animator.loop = true;
        animator.play("Idle", 200ms);
        this.log += $"breath {await animator.animation_event("breath")} {await animator.animation_event("breath")} ";
        this.log += $"none {await animator.animation_event("laugh")} ";
        let waits = animator.animation_event("breath");
        destroy(nodes.Model);
        this.log += $"gone {await waits}";
    }
    on fixed_tick(dt) { this.tick += 1; }
    func on_animation_event(name: text) { this.heard = this.tick; this.told += $"{name}@{this.tick} "; }
}"#,
        "entity Probe { Probe probe {}, entity Model { Animator3D animator {}, Mesh3D mesh { asset: \"assets/models/hero.glb\" } } }",
    );
    game.host.record_history(400);
    let hero = AssetPath::new("assets/models/hero.glb");
    let run = |game: &mut Game, to: u64| {
        while game.host.tick() < to {
            game.step();
        }
    };
    // The model is still on its way. Nobody knows what its clips have.
    run(&mut game, 20);
    assert_eq!(game.text("log"), "");
    provide_rig(&mut game.world, &hero, Some(&Arc::new(clips())));
    let event = |(clip, name, time): (&str, &str, f32)| ClipEvent3D { clip: clip.into(), name: name.into(), time };
    provide_events(&mut game.world, &hero, &[("Attack", "hit", 0.5), ("Idle", "breath", 0.25)].map(event).into());
    run(&mut game, 300);
    let (log, told) = (game.text("log"), game.text("told"));
    assert_eq!(log, "hit true true again false breath true true none false gone false");
    let names: Vec<_> = told.split_whitespace().map(|told| told.split_once('@').unwrap().0).collect();
    assert_eq!(names, ["hit", "breath", "breath"], "{told}");
    for back in [30, 60, 100, 150] {
        game.host.rewind_to_tick(&mut game.world, back).unwrap();
        run(&mut game, 300);
        assert_eq!((game.text("log"), game.text("told")), (log.clone(), told.clone()), "from tick {back}");
    }
    assert_eq!(game.host.take_output(), "");
}

/// Somebody who walks is asked in the same way, and the clip that an order plays may be on a model below.
#[test]
fn a_script_waits_for_a_moment_of_a_clip_that_a_figure_was_ordered_to_play() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on ready {
        let guard = nodes.Guard.locomotion;
        let plays = guard.play("Attack");
        this.log += $"hit {await guard.animation_event("hit")} {plays.running} ";
        this.log += $"over {await plays} ";
        // It stands again, and that clip has nothing of this name.
        this.log += $"again {await guard.animation_event("hit")} ";
        guard.play("Attack");
        let waits = guard.animation_event("hit");
        await 5fr;
        destroy(nodes.Guard);
        this.log += $"gone {await waits}";
    }
    on fixed_tick(dt) { this.tick += 1; }
}"#,
        "entity Probe { Probe probe {}, entity Guard {
            CharacterBody3D body {},
            Locomotion3D locomotion {},
            entity Model { Animator3D animator {}, Mesh3D mesh { asset: \"assets/models/hero.glb\" } }
         } }
         entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (30, 1, 30) } }",
    );
    let hero = AssetPath::new("assets/models/hero.glb");
    provide_rig(&mut game.world, &hero, Some(&Arc::new(Rig { clips: clips().clips, ..doll() })));
    let hit = ClipEvent3D { clip: "Attack".into(), name: "hit".into(), time: 0.5 };
    provide_events(&mut game.world, &hero, &[hit].into());
    for _ in 0..200 {
        game.step();
    }
    assert_eq!(game.text("log"), "hit true true over true again false gone false");
    assert_eq!(game.host.take_output(), "");
}

/// The floor and the clips of a figure are read while the game runs already.
#[test]
fn a_model_that_arrives_is_not_there_in_the_ticks_before_it() {
    const TICKS: u64 = 200;
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on ready { nodes.Model.animator.loop = false; nodes.Model.animator.play("Attack"); }
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 100 { scene.Crate.position = vec3(0.0, 3.0, 0.0); }
    }
    func on_finished(clip: text) { this.log += $"{clip}@{this.tick} "; }
}"#,
        "entity Probe { Probe probe {}, entity Model { Animator3D animator {}, Mesh3D mesh { asset: \"assets/models/hero.glb\" } } }
         entity Crate { position: (0, 3, 0), RigidBody3D body {}, Collider3D hull { shape: box, size: (1, 1, 1) } }
         entity Floor { Mesh3D mesh { asset: \"assets/models/floor.glb\" }, Collider3D hull { shape: mesh } }",
    );
    game.host.record_history(500);
    game.host.keep_whole_every(30);
    let digest = |game: &Game| game.host.state_digest(&game.world).unwrap();
    let mut states = vec![digest(&game)];
    for tick in 1..=TICKS {
        match tick {
            41 => provide_rig(&mut game.world, &AssetPath::new("assets/models/hero.glb"), Some(&Arc::new(clips()))),
            91 => {
                let floor = CollisionMesh {
                    positions: [[-9.0, 0.0, -9.0], [-9.0, 0.0, 9.0], [9.0, 0.0, -9.0], [9.0, 0.0, 9.0]].into(),
                    indices: [[0, 1, 2], [2, 1, 3]].into(),
                    ..Default::default()
                };
                provide_collision(&mut game.world, &AssetPath::new("assets/models/floor.glb"), &floor);
            }
            _ => (),
        }
        game.step();
        states.push(digest(&game));
    }
    assert!(game.at("Crate").y > 0.4, "it lies on the floor: {}", game.at("Crate"));
    assert!(game.text("log").starts_with("Attack@"), "{}", game.text("log"));
    assert_eq!(game.host.whole_ticks(), [0, 30, 40, 70, 90, 120, 150, 180]);
    // Going to 40 or 90 shows what came in after them too, which is where the next tick begins.
    let steps = [(150, 150), (149, 149), (199, 199), (100, 100), (91, 91), (85, 70), (35, 30), (20, 0), (110, 110), (TICKS, TICKS)];
    for (tick, shown) in steps {
        game.host.rewind_to_tick(&mut game.world, tick).unwrap();
        assert_eq!(game.host.tick(), shown);
        // The first one is kept when the world of the bodies is there, which it was not yet.
        assert!(shown == 0 || digest(&game) == states[shown as usize], "tick {shown} is another one");
    }
    let status = game.host.time_travel_status();
    assert_eq!((status.differs, status.exact_from), (None, 90));
    let said = game.host.take_output();
    assert_eq!(said.matches("Ticks before 90 can't be replayed").count(), 1, "{said}");

    // One that arrives while somebody looks at the past is there from then on, whichever tick comes next.
    game.host.rewind_to_tick(&mut game.world, 100).unwrap();
    provide_rig(&mut game.world, &AssetPath::new("assets/models/doll.glb"), Some(&Arc::new(doll())));
    for (tick, shown) in [(155, 150), (TICKS, TICKS), (155, 150)] {
        game.host.rewind_to_tick(&mut game.world, tick).unwrap();
        assert_eq!(game.host.tick(), shown);
        assert!(digest(&game) == states[shown as usize], "tick {shown} is another one");
    }
    for tick in 151..=TICKS {
        game.step();
        assert!(digest(&game) == states[tick as usize], "tick {tick} went elsewhere");
    }
    game.host.rewind_to_tick(&mut game.world, 165).unwrap();
    assert!(game.host.tick() == 165 && digest(&game) == states[165]);
}

#[test]
fn what_a_figure_does_is_told_once_and_again_after_going_back() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        let ragdoll = nodes.Model.ragdoll;
        if this.tick == 5 { ragdoll.active = true; ragdoll.apply_impulse(vec3(0.0, 0.0, 40.0)); }
        if ragdoll.state == lying { ragdoll.active = false; }
    }
    func on_ragdoll(state) { this.log += $"{state}@{this.tick}{state == nodes.Model.ragdoll.state} "; }
}
behaviour Other { var log: text = ""; func on_ragdoll(state) { this.log += state; } }"#,
        "entity Probe { Probe probe {}, entity Model {
            Mesh3D mesh { asset: \"assets/models/doll.glb\" }, Animator3D animator {}, Ragdoll3D ragdoll { fade: 0.2 },
         } }
         entity Far { Other probe {} }
         entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (30, 1, 30) } }",
    );
    provide_rig(&mut game.world, &AssetPath::new("assets/models/doll.glb"), Some(&Arc::new(doll())));
    game.host.record_history(600);
    (0..500).for_each(|_| game.step());
    let log = game.text("log");
    let told: Vec<_> = log.split_whitespace().map(|one| one.split_once('@').unwrap()).collect();
    assert_eq!(told.iter().map(|(state, _)| *state).collect::<Vec<_>>(), ["falling", "lying", "up"], "{log}");
    assert!(told.iter().all(|(_, when)| when.ends_with("true")), "the figure is in that state by then: {log}");
    let ticks: Vec<u64> = told.iter().map(|(_, when)| when.trim_end_matches("true").parse().unwrap()).collect();
    // Also from and to the ticks around a change, which is told in the tick after the one that made it.
    let around: Vec<u64> = ticks.iter().flat_map(|tick| [tick - 1, *tick, tick + 1]).chain([ticks[0] + 10]).collect();
    for from in ticks.iter().copied().chain([500]) {
        for back in around.iter().copied().filter(|back| *back <= from) {
            game.host.rewind_to_tick(&mut game.world, from).unwrap();
            game.host.rewind_to_tick(&mut game.world, back).unwrap();
            // The script counts a tick only after it was told.
            let known = log.split_inclusive(' ').zip(&ticks).filter(|(_, tick)| **tick < back).map(|(one, _)| one);
            assert_eq!(game.text("log"), known.collect::<String>(), "from {from} back to {back}");
            (back..500).for_each(|_| game.step());
            assert_eq!(game.text("log"), log, "from {from} back to {back} and on");
        }
    }
    assert_eq!(game.host.script_field(game.entity("Far"), "probe", "log"), Some(Value::String(String::new())));
}

#[test]
fn scripts_change_the_environment_and_the_renderer() {
    const SCRIPT: &str = "behaviour Probe { var ok: text = \"\"; on ready {
        environment.gi.mode = sky;
        environment.exposure.bias = -1.0;
        let fog = environment.fog;
        fog.density = 0.25;
        fog.height = 3.0;
        fog.falloff = 0.5;
        environment.bloom.intensity = 0;
        environment.weather.rain = 0.5;
        environment.antialiasing = false;
        pipeline3d.debug_view = \"clusters\";
        this.ok = pipeline3d.set_preset(quality) ? \"set\" : \"refused\";
        if (pipeline3d.set_preset(ultra)) this.ok = \"no such preset\";
    } }";
    // The scene's own, or one that is made.
    for own in ["entity World { Environment3D surroundings { fog: { anisotropy: 0.6 } } }", ""] {
        let mut game = Game::new(SCRIPT, &format!("entity Probe {{ Probe probe {{}} }} {own}"));
        assert_eq!(game.host.pipeline3d(), Default::default());
        game.step();
        game.step();
        assert_eq!(game.text("ok"), "set");
        let asked = game.host.pipeline3d();
        assert_eq!((asked.debug_view, asked.preset), (DebugView::Clusters, Some(Preset3D::Quality)));
        let found: Vec<_> =
            game.world.iter().filter_map(|(id, _)| game.world.get::<Environment3D>(id)).collect();
        let [environment] = found[..] else { panic!("{} environments", found.len()) };
        assert_eq!(environment.gi.mode, horizon::components3d::Gi3D::Sky);
        let fog = &environment.fog;
        assert_eq!((environment.exposure.bias, fog.density, fog.height, fog.falloff), (-1.0, 0.25, 3.0, 0.5));
        assert_eq!((environment.bloom.intensity, environment.bloom.threshold, environment.antialiasing), (0.0, 1.0, false));
        assert_eq!(fog.anisotropy, if own.is_empty() { 0.3 } else { 0.6 });
        let rain: Vec<f32> = game.world.iter().filter_map(|(id, _)| game.world.get::<Weather>(id)).map(|weather| weather.rain).collect();
        assert_eq!(rain, [0.5]);
    }
}

#[test]
fn a_script_changes_what_a_figure_wears() {
    const SCRIPT: &str = "behaviour Probe { var tick: int = 0; on fixed_tick(dt) {
        this.tick += 1;
        let outfit = nodes.Ada.outfit;
        if this.tick == 1 { outfit.wear(garments.dress, tint: 0xff0000); outfit.wear(\"clothes/tights.garment.hor\", denier: 40); }
        if this.tick == 2 { outfit.take_off(skin); outfit.wear(garments.shirt); outfit.wear(\"scarf\"); }
    } }";
    let scene = "scene 3d
entity Probe { Probe probe {}, entity Ada {
    Mesh3D mesh { asset: \"ada.glb\" }, Animator3D animator {}, Outfit3D outfit {}, Garment3D shirt { garment: \"clothes/shirt.garment.hor\" },
} }";
    let garment = |slot: &str| format!("let garment = {{ slot: \"{slot}\", model: \"clothes/{slot}.glb\" }};");
    let [dress, tights, shirt] = ["full", "skin", "top"].map(garment);
    let files = Files::new(&[
        ("scripts/Probe.hor", SCRIPT),
        ("scenes/Main.scene.hor", scene),
        ("clothes/dress.garment.hor", &dress),
        ("clothes/tights.garment.hor", &tights),
        ("clothes/shirt.garment.hor", &shirt),
        ("clothes/wrong.garment.hor", "let garment = { slot: \"top\" };"),
    ]);
    let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
    game.host.record_history(20);
    let wears = |game: &Game| -> Vec<(String, f32)> {
        let entity = game.world.entity(game.entity("Ada")).unwrap();
        horizon::components3d::worn(&game.world, entity).map(|(_, own, _)| (own.garment.as_str().to_owned(), own.denier)).collect()
    };
    let named = |name: &str, denier: f32| (format!("clothes/{name}.garment.hor"), denier);
    let expected = [vec![named("dress", 0.0), named("tights", 40.0)], vec![named("shirt", 0.0)]];
    game.step();
    assert_eq!(wears(&game), expected[0]);
    game.step();
    assert_eq!(wears(&game), expected[1]);
    let said = game.host.take_output();
    for why in ["clothes/wrong.garment.hor: model is missing", "`wear` has no effect: garment `scarf` not found"] {
        assert!(said.contains(why), "{why}: {said}");
    }
    game.host.rewind_to_tick(&mut game.world, 1).unwrap();
    assert_eq!(wears(&game), expected[0]);
    game.step();
    assert_eq!(wears(&game), expected[1]);
}

// ---- the character controller ---------------------------------------------------------------

const COURSE: &str = "scenes/Course.scene.hor";
const TICKS: u64 = 260;

/// What the player presses: runs, jumps on the way, and stops at the wall.
fn play(tick: u64) -> TickInput {
    let forward = (20..240).contains(&tick);
    let jump = (60..80).contains(&tick);
    TickInput::default()
        .with("move_y", f32::from(u8::from(forward)), forward, false)
        .with("look_x", if tick < 5 { 0.5 } else { -0.4 }, true, false)
        .with("jump", f32::from(u8::from(jump)), jump, tick == 60)
        .with("sprint", 1.0, tick > 220, tick == 221)
        .with("crouch", 0.0, false, false)
}

/// Plays from `start` on, and returns where the hero was and all of the state after every tick.
fn run_course(game: &mut Game, from: u64, to: u64) -> Vec<(Vec3, String)> {
    (from..=to)
        .map(|tick| {
            game.step_with(&play(tick));
            (game.at("Hero"), game.state())
        })
        .collect()
}

fn same(name: &str, from: u64, a: &[(Vec3, String)], b: &[(Vec3, String)]) {
    assert_eq!(a.len(), b.len());
    for (tick, (a, b)) in (from..).zip(a.iter().zip(b)) {
        if a != b {
            let at = a.1.bytes().zip(b.1.bytes()).take_while(|(a, b)| a == b).count();
            let around = |text: &str| {
                String::from_utf8_lossy(&text.as_bytes()[at.saturating_sub(160)..text.len().min(at + 80)]).into_owned()
            };
            panic!("{name}, tick {tick}, {} and {}:\n{:?}\n{:?}", a.0, b.0, around(&a.1), around(&b.1));
        }
    }
}

/// Goes through the course, back to its middle and through the rest again. The world has to be the same one for
/// every tier, because a snapshot has its number in it.
fn course(name: &str, game: &mut Game, start: &WorldSnapshot) -> Vec<(Vec3, String)> {
    game.world.restore(start, game.host.codecs()).unwrap();
    game.host.record_history(TICKS as usize + 4);
    assert_eq!(game.host.vm().has_native(), name != "VM", "{name}");
    let first = run_course(game, 1, TICKS);
    for back_to in [130, 62, 0] {
        game.host.rewind_to_tick(&mut game.world, back_to).unwrap();
        let again = run_course(game, back_to + 1, TICKS);
        same(&format!("{name} after a rewind to {back_to}"), back_to + 1, &first[back_to as usize..], &again);
    }
    assert_eq!(game.host.take_output(), "");
    first
}

fn walks_the_course(run: &[(Vec3, String)]) {
    let at = |tick: usize| run[tick - 1].0;
    assert!(at(19).distance(Vec3::new(0.0, 0.0, 4.0)) < 0.05, "stands on the floor: {}", at(19));
    // 4.5 m/s, after a moment to get there.
    let walked = at(50).z - at(59).z;
    assert!((walked - 4.5 * 9.0 / 60.0).abs() < 0.02, "{walked}");
    // Up as high as `jump_height` says, and down again.
    let top = run[59..110].iter().map(|(at, _)| at.y).fold(0.0, f32::max);
    assert!((1.05..1.3).contains(&top), "jumped {top}");
    // Up the step of 0.3, which is not a jump.
    let up = run.iter().rposition(|(at, _)| at.y < 0.15).expect("it starts below") + 2;
    assert!((at(up).z + 2.0).abs() < 0.6, "climbs at {}", at(up));
    // Stopped by the wall, whose face is at z = -6, by a capsule of 0.35, sprinting or not.
    for tick in [200, 239, 260] {
        assert!((at(tick).z + 5.65).abs() < 0.06, "tick {tick}: {}", at(tick));
        assert!((at(tick).y - 0.3).abs() < 0.04, "tick {tick}: {}", at(tick));
    }
}

/// The camera of the character is on an arm of its own. If the whole character is turned, as by a place to start, before
/// the game begins or while it runs, the camera looks the way of that place, and forwards is there too.
#[test]
fn the_character_looks_and_goes_the_way_it_is_put_down() {
    use horizon::glam::{Affine3, Quat};
    for tick in [0, 5] {
        let mut game = boot(&Files::course(), COURSE, on_the_vm);
        (0..tick).for_each(|_| game.step());
        let hero = game.entity("Hero");
        let place = Affine3::from_rotation_translation(Quat::from_rotation_y(90f32.to_radians()), Vec3::new(0.0, 0.05, 6.0));
        assert!(game.world.set_world_matrix(hero, place));
        game.step();
        let ahead = |game: &Game, name: &str| -> Vec3 {
            (game.world.world_matrix(game.entity(name)).unwrap().matrix3 * -Vec3::Z).normalize()
        };
        for name in ["Pivot", "Mannequin"] {
            let ahead = ahead(&game, name);
            assert!(ahead.x < -0.95, "{name} looks to {ahead} after {tick} ticks");
        }
        let from = game.at("Hero");
        let forwards = TickInput::default().with("move_y", 1.0, true, false);
        (0..40).for_each(|_| game.step_with(&forwards));
        let way = game.at("Hero") - from;
        assert!(way.x < -1.5 && way.z.abs() < 0.05, "it goes {way} after {tick} ticks");
    }
}

#[test]
fn time_travel_3d_replays_to_the_same_digest() {
    let mut game = boot(&Files::course(), COURSE, on_the_vm);
    let start = game.world.snapshot(game.host.codecs()).unwrap();
    walks_the_course(&course("VM", &mut game, &start));
}

/// A game being worked on is compiled while it runs, and plays as on the VM, also after a rewind.
#[test]
fn the_course_is_the_same_compiled_in_development() {
    let files = Files::course();
    let mut vm = boot(&files, COURSE, on_the_vm);
    let start = vm.world.snapshot(vm.host.codecs()).unwrap();
    let expected = course("VM", &mut vm, &start);
    let host = GameplayHost::for_project(files.project(), Some(files.assets(COURSE))).unwrap();
    let mut game = Game { host, world: vm.world };
    assert!(game.host.vm_mut().await_native(std::time::Duration::from_secs(60)));
    same("compiled", 1, &expected, &course("compiled", &mut game, &start));
    assert!(game.host.vm().has_native());
}

/// A game with every way to change something: by scripts, by the engine between two ticks and by the editor, with
/// entities that come and go, below others and on their own, and an edit of a script in the middle.
struct Busy {
    in_space: bool,
    files: Files,
    script: ScriptSource,
    edited: ScriptSource,
}

impl Busy {
    const TICKS: u64 = 90;
    const SCRIPT: &str = r#"behaviour Probe(step: f32 = 0.25) {
    var tick: int = 0;
    var kept = null;
    var sum: f32 = 0.0;
    var seen: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        let t = this.tick;
        this.seen = "";
        for (other in world.query(busy)) {
            this.seen += $"{other.world_position.x},{other.rotation.y},{other.enabled};";
            this.sum += other.position.y;
        }
        if (t % 3 == 0) scene.Tower.position = scene.Tower.position + vec3(this.step, 0.0, 0.0);
        if (t % 5 == 0) scene.Top.transform.rotation = vec3(0.0, t as f32, 0.0);
        if (t % 7 == 0) scene.Flag.world_position = vec3(1.0, t as f32, 2.0);
        if (t % 11 == 0) scene.Tower.enabled = !scene.Tower.enabled;
        if (t % 4 == 1) scene.Eye.eye.fov = scene.Eye.eye.fov + this.step * 1deg;
        // The same vector in a view, in a field, and changed in place.
        if (t % 13 == 2) { this.kept = [1.0, t as f32, 3.0]; scene.Eye.position = this.kept; }
        if (t % 13 == 6) this.kept[0] = t as f32;
        // Written, and as it was before.
        if (t % 6 == 2) { let at = scene.Still.position; scene.Still.position = vec3(9.0, 9.0, 9.0); scene.Still.position = at; }
        // A list that is part of a component, changed in place.
        if (t % 10 == 3) scene.Still.hull.layer.push(t % 20 + 2);
        if (t % 10 == 8) scene.Still.hull.layer = [1];
        this.seen += $"{scene.Still.hull.layer}";
        if (t % 8 == 3) spawn(prefabs.shot, at: scene.Top.world_position);
    }
}"#;
    /// The same in 2D.
    const FLAT: &[(&str, &str)] = &[
        ("scene.Still.hull.layer.push(t % 20 + 2)", "scene.Still.position = (3.0, 3.0)"),
        ("scene.Still.hull.layer = [1]", "scene.Still.position = (3.0, 2.0)"),
        ("scene.Still.hull.layer", "scene.Still.position"),
        ("vec3(this.step, 0.0, 0.0)", "(this.step, 0.0)"),
        ("transform.rotation = vec3(0.0, t as f32, 0.0)", "rotation = (t as f32) * 1deg"),
        ("rotation.y", "rotation"),
        ("vec3(1.0, t as f32, 2.0)", "(1.0, t as f32)"),
        ("[1.0, t as f32, 3.0]", "[1.0, t as f32]"),
        ("vec3(9.0, 9.0, 9.0)", "(9.0, 9.0)"),
        ("vec3(0.0, 0.5, 0.0)", "(0.0, 0.5)"),
        ("this.step * 1deg", "this.step"),
        ("eye.fov + 1deg", "eye.range + 1.0"),
        ("eye.fov", "eye.range"),
        ("Camera3D eye { fov: 40deg }", "Light2D eye { range: 40 }"),
        ("Camera3D eye { fov: 33deg }", "Light2D eye { range: 33 }"),
        ("PrototypeBlock3D block { size: (1, 1, 1) }", "Hurtbox2D block { size: (1, 1) }"),
        ("Collider3D hull { shape: box }", "Collider2D hull { size: (1, 1) }"),
        ("RigidBody3D", "RigidBody2D"),
        ("rotation: (0, 30, 0)", "rotation: 30deg"),
        ("scale: (2, 2, 2)", "scale: (2, 2)"),
        ("(3, 2, 1)", "(3, 2)"),
        ("(0, 1, 0)", "(0, 1)"),
        ("(0, 2, 0)", "(0, 2)"),
        ("(1, 0, 0)", "(1, 0)"),
        ("(20, 6, 0)", "(20, 6)"),
        (" 3d\n", " 2d\n"),
    ];
    const SHOT: &str = r#"behaviour Shot(life: int = 14) {
    on fixed_tick(dt) {
        this.life -= 1;
        me.position = me.position + vec3(0.0, 0.5, 0.0);
        me.eye.fov = me.eye.fov + 1deg;
        if (this.life <= 0) destroy(me);
    }
}"#;

    fn new(in_space: bool) -> Self {
        let mut files = Files::scene(
            Self::SCRIPT,
            "entity Probe { Probe probe {} }
            entity Eye { tags: [busy], Camera3D eye { fov: 40deg } }
            entity Still { tags: [busy], position: (3, 2, 1), Collider3D hull { shape: box } }
            entity Tower { tags: [busy], position: (0, 1, 0), entity Top { tags: [busy], position: (0, 2, 0), rotation: (0, 30, 0),
                entity Flag { tags: [busy], position: (1, 0, 0), scale: (2, 2, 2), PrototypeBlock3D block { size: (1, 1, 1) } } } }
            entity Crate { tags: [busy], position: (20, 6, 0), RigidBody3D body { mass: 10 }, Collider3D hull { shape: box } }",
        );
        files.0.insert("scripts/Shot.hor".into(), Self::SHOT.into());
        let shot = "prefab 3d\nentity Shot { tags: [busy], Camera3D eye { fov: 33deg }, Shot shot {} }";
        files.0.insert("prefabs/shot.prefab.hor".into(), shot.into());
        if !in_space {
            for text in files.0.values_mut() {
                let flat = Self::FLAT.iter().fold(String::from_utf8(text.clone()).unwrap(), |text, (a, b)| text.replace(a, b));
                *text = flat.into_bytes();
            }
        }
        let script = String::from_utf8(files.0["scripts/Probe.hor"].clone()).unwrap();
        let edited = script.replace("t % 3 == 0", "t % 2 == 0").replace("var seen", "var extra: int = 5;\n    var seen");
        let [script, edited] = [script, edited].map(|text| ScriptSource::new("scripts/Probe.hor", text));
        Self { in_space, files, script, edited }
    }

    /// What is not a script's doing, before `tick`.
    fn meddle(&self, game: &mut Game, tick: u64) {
        let (eye, tower) = (game.entity("Eye"), game.entity("Tower"));
        if tick % 9 == 0 {
            match self.in_space {
                true => game.world.get_mut::<Camera3D>(eye).unwrap().fov = 20.0 + tick as f32,
                false => game.world.get_mut::<SceneLight2D>(eye).unwrap().0.range = 20.0 + tick as f32,
            }
        }
        if tick % 10 == 4 {
            match self.in_space {
                true => game.world.entity_mut(tower).unwrap().transform3d_mut().unwrap().position.y += 1.0,
                false => game.world.transform_mut(tower).unwrap().position.y += 1.0,
            }
        }
        if tick % 17 == 0 {
            let still = game.entity("Still");
            let parent = game.world.parent_of(still).flatten();
            game.world.set_parent(still, if parent.is_some() { None } else { Some(tower) }).unwrap();
        }
        if tick % 19 == 0 {
            let flag = game.entity("Flag");
            let enabled = game.world.entity(flag).unwrap().enabled;
            game.world.set_entity_enabled(flag, !enabled);
        }
        if tick % 23 == 0 {
            let probe = game.entity("Probe");
            game.host.set_script_field(probe, "probe", "step", &Value::Number(tick as f64 / 100.0)).unwrap();
            game.host.set_script_field(eye, "eye", if self.in_space { "fov" } else { "range" }, &Value::Number(tick as f64)).unwrap();
        }
    }

    fn run(&self, game: &mut Game, from: u64) -> Vec<(Vec3, String)> {
        let tower = game.entity("Tower");
        (from..=Self::TICKS)
            .map(|tick| {
                self.meddle(game, tick);
                if tick == 60 {
                    game.host.reload_scripts(&mut game.world, std::slice::from_ref(&self.edited)).unwrap();
                }
                game.step();
                let at = if self.in_space { game.at("Tower") } else { game.world.world_position(tower).unwrap().extend(0.0) };
                let layers = game.world.get::<Collider3D>(game.entity("Still")).map_or(0, |hull| hull.layer);
                if self.in_space && tick % 10 == 3 {
                    assert_eq!(layers, 1 | 1 << (tick % 20 + 1), "tick {tick}: what a script puts into a list arrives");
                }
                (at, format!("{layers} {}", game.state()))
            })
            .collect()
    }

    /// Plays it all, and again from ticks before and after the edit.
    fn play(&self, name: &str, game: &mut Game, start: &WorldSnapshot) -> Vec<(Vec3, String)> {
        game.world.restore(start, game.host.codecs()).unwrap();
        game.host.record_history(Self::TICKS as usize + 4);
        // Nobody tells the history of `meddle`, so ticks can't be played again.
        game.host.keep_whole_every(1);
        let first = self.run(game, 1);
        for back_to in [75, 61, 59, 33, 0] {
            // Whoever goes on from an older tick does so with the script that was saved last, so it is the first one again
            // before the edit comes a second time.
            if back_to < 59 {
                game.host.reload_scripts(&mut game.world, std::slice::from_ref(&self.script)).unwrap();
            }
            game.host.rewind_to_tick(&mut game.world, back_to).unwrap();
            let again = self.run(game, back_to + 1);
            same(&format!("{name} after a rewind to {back_to}"), back_to + 1, &first[back_to as usize..], &again);
        }
        assert_eq!(game.host.take_output(), "", "{name}");
        first
    }
}

/// The host copies only what somebody changed between the world and the scripts. That gives what copying everything
/// gives, after every tick, on the VM and compiled, also after going back and after an edit.
#[test]
fn copying_what_changed_is_the_same_as_copying_everything() {
    const SCENE: &str = "scenes/Main.scene.hor";
    for in_space in [true, false] {
        let busy = Busy::new(in_space);
        let mut game = boot(&busy.files, SCENE, on_the_vm);
        game.host.look_at_everything(true);
        let start = game.world.snapshot(game.host.codecs()).unwrap();
        let expected = busy.play("everything", &mut game, &start);
        assert!(expected.iter().any(|(_, state)| state.contains("Shot")));
        assert!(expected.windows(2).all(|two| two[0].1 != two[1].1));
        let mut world = game.world;
        for name in ["VM", "compiled"] {
            let project = busy.files.project();
            let assets = Some(busy.files.assets(SCENE));
            let host = match name {
                "VM" => on_the_vm(project, assets),
                _ => GameplayHost::for_project(project, assets).unwrap(),
            };
            let mut game = Game { host, world };
            if name == "compiled" {
                assert!(game.host.vm_mut().await_native(std::time::Duration::from_secs(60)));
            }
            same(name, 1, &expected, &busy.play(name, &mut game, &start));
            world = game.world;
        }
    }
}

/// The same with a scene that is changed at random between the ticks, and scripts that write into any part of it.
#[test]
fn copying_what_changed_misses_nothing_in_a_random_run() {
    const SCRIPT: &str = r#"behaviour Probe {
    var random: int = 1;
    var seen: text = "";
    func below(end: int): int { this.random = (this.random * 1103 + 12345) % 65536; return this.random / 8 % end; }
    on fixed_tick(dt) {
        this.seen = "";
        var things = world.query(thing);
        for (other in things) {
            this.seen += $"{other.name},{other.world_position},{other.rotation},{other.scale},{other.enabled},{other.hull.layer},{other.hull.size};";
        }
        this.seen += $"{try nodes.T1.world_position else 0},{try nodes.T2.New.name else 0},{try me.T1.id else 0};";
        for (other in things) this.seen += $"{try other.T1.id else 0},{try other.New.world_position else 0},{other.hull.layer};";
        // The list is the script's to change, and the next one is whole again.
        if (this.below(5) == 0 && things.length > 0) things.pop();
        if (things.length == 0) return;
        for (i in 0..3) {
            let it = things[this.below(things.length)];
            this.change(it, this.below(12), this.below(5));
        }
    }
    func change(it, what: int, n: int) {
        if (what == 0) it.position = it.position + vec3(n as f32, 0.0, 0.0);
        if (what == 1) it.enabled = !it.enabled;
        if (what == 2) it.hull.layer.push(n + 2);
        if (what == 3) it.hull.layer = [n + 1];
        if (what == 4) it.hull.size = vec3(1.0, n as f32 + 1.0, 1.0);
        if (what == 5) it.scale = vec3(1.0, 1.0, n as f32 + 1.0);
        if (what == 6) it.world_position = vec3(n as f32, 1.0, 1.0);
        if (what == 7) it.rotation = vec3(0.0, n as f32 * 10.0, 0.0);
        if (what == 8) spawn(prefabs.thing, at: it.world_position);
        if (what == 9 && n < 3) destroy(it);
    }
}"#;
    let things: String = (0..12)
        .map(|i| {
            format!("entity T{i} {{ tags: [thing], position: ({i}, 0, 0), Collider3D hull {{}}, entity U{i} {{ tags: [thing], Collider3D hull {{}} }} }}\n")
        })
        .collect();
    let mut files = Files::scene(SCRIPT, &format!("entity Probe {{ Probe probe {{}} }}\n{things}"));
    let thing = "prefab 3d\nentity New { tags: [thing], Collider3D hull {} }";
    files.0.insert("prefabs/thing.prefab.hor".into(), thing.into());
    let mut runs = [true, false].map(|everything| {
        let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
        game.host.look_at_everything(everything);
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        // xorshift64*
        let mut below = move |end: usize| {
            seed ^= seed >> 12;
            seed ^= seed << 25;
            seed ^= seed >> 27;
            (seed.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % end
        };
        let mut kept = None;
        let mut seen = Vec::new();
        for tick in 0..if cfg!(debug_assertions) { 600 } else { 2_000 } {
            for _ in 0..below(3) {
                let probe = game.entity("Probe");
                let world = &mut game.world;
                let alive: Vec<_> = world.iter().map(|(id, _)| id).filter(|id| *id != probe).collect();
                if alive.len() < 4 {
                    break;
                }
                let [id, other] = [(); 2].map(|_| alive[below(alive.len())]);
                let n = below(5);
                match below(10) {
                    0 | 1 => {
                        let pose = world.entity_mut(id).unwrap().transform3d_mut().unwrap();
                        (pose.position.y, pose.scale.x) = (n as f32, 1.0 + (n % 2) as f32);
                    }
                    2 => drop(world.set_parent(id, [None, Some(probe), Some(other)][n.min(2)])),
                    3 => drop(world.set_entity_enabled(id, n > 1)),
                    // Without anybody being told.
                    4 => world.entity_mut(id).unwrap().enabled ^= true,
                    5 => {
                        let tags = [&["thing"][..], &[], &["other", "thing"]][n % 3];
                        world.entity_mut(id).unwrap().tags = tags.iter().map(|&tag| tag.into()).collect();
                    }
                    6 => {
                        if let Some(hull) = world.get_mut::<Collider3D>(id) {
                            (hull.layer, hull.size.x) = (1 << n, 1.0 + n as f32);
                        }
                    }
                    8 => world.entity_mut(id).unwrap().name = ["T1", "T2", "New", "", "hull"][n].into(),
                    7 if alive.len() > 20 => drop(world.destroy(id)),
                    _ => {}
                }
            }
            match (below(40), kept.take()) {
                (0, None) => kept = Some(game.world.snapshot(game.host.codecs()).unwrap()),
                (0 | 1, Some(kept)) => game.world.restore(&kept, game.host.codecs()).unwrap(),
                (_, before) => kept = before,
            }
            game.step();
            if below(3) == 0 {
                game.host.frame_tick(&mut game.world, DT).unwrap();
            }
            let hulls: Vec<_> = game.world.iter().map(|(id, _)| game.world.get::<Collider3D>(id).cloned()).collect();
            seen.push(format!("tick {tick}: {} {hulls:?}", game.text("seen")));
        }
        assert_eq!(game.host.take_output(), "");
        seen
    });
    let [thorough, quick] = &mut runs;
    assert!(thorough.iter().any(|seen| seen.contains("New")));
    for (thorough, quick) in thorough.iter().zip(quick) {
        assert_eq!(thorough, quick);
    }
}

/// `world.all(SpawnPoint)` follows what comes, goes and is switched off, and is what it was after going back. An entity is
/// found by each of its tags.
/// Hex writes a behaviour beside each of its four ready kinds of markers, and `Markers.hor` here is what it writes. A test
/// of Hex holds the two the same.
#[test]
fn the_ready_markers_of_hex_work_without_a_script_of_ones_own() {
    let files = Files::from_disk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/markers3d_fixture"));
    let mut games = vec![boot(&files, "scenes/Main.scene.hor", on_the_vm)];
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    games.push(boot_compiled(&files));
    for mut game in games {
        // Whoever starts goes to the left, as the marker looks, past two checkpoints and into the pit.
        let mut heard = 0;
        let mut walk = |game: &mut Game, ticks: usize| -> Vec<Vec3> {
            let step = |_| {
                game.step();
                assert_eq!(game.host.take_output(), "");
                let sounds = game.host.take_sounds();
                heard += sounds.iter().filter(|sound| matches!(sound, SoundRequest::Once { at: Some(at), .. } if at.y == 3.0)).count();
                game.world.find("Walker").map_or(Vec3::ZERO, |walker| game.world.world_matrix(walker).unwrap().translation.into())
            };
            (0..ticks).map(step).collect()
        };
        // Until shortly after they are back. The first checkpoint doesn't count as long as the second one is there, so they
        // may not be past it already when that is switched off.
        let way = walk(&mut game, 340);
        assert_eq!(game.world.entities_with_tag("player").count(), 1, "the place without a prefab is left to a script");
        assert!(way.iter().skip(5).all(|at| (at.z - 2.0).abs() < 0.1), "it goes the way that the marker looks");
        // Where they fall in, and where they are a tick later.
        let back = |way: &[Vec3]| {
            let at = way.windows(2).position(|two| two[1].x > two[0].x + 3.0).expect("nobody came back from the pit");
            (way[at].x, way[at + 1].x)
        };
        let (from, to) = back(&way);
        assert!(from < -21.0, "{from} is before the pit");
        assert!((to + 10.0).abs() < 0.5, "{to} is not the second checkpoint, which counts more than the first behind it");
        // One that is switched off doesn't count, and without any it is the place where they began.
        for (gone, wanted) in [("Second", -16.0), ("First", 0.0)] {
            let gone = game.entity(gone);
            assert!(game.world.set_entity_enabled(gone, false));
            let to = back(&walk(&mut game, 420)).1;
            assert!((to - wanted).abs() < 0.5, "{to} is not at {wanted}");
        }
        assert!((6..=16).contains(&heard), "{heard} times in 20 seconds");
    }
}

#[test]
fn a_script_asks_for_every_component_of_a_kind_and_for_a_tag_of_several() {
    const SCRIPT: &str = r#"enum Team { red, blue }

/// Where a team begins.
@marker(icon: person, color: 0x5AA9E6, shape: figure) @needs(each: team)
component SpawnPoint { team: Team = red, tint: color = 0xF2A33A, wait: int in 0 to 10 = 2 }
component Unused { }

behaviour Probe {
    var seen: text = "";
    var tagged: text = "";
    var none: int = -1;
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if (this.tick == 3) { destroy(world.all(SpawnPoint)[0].entity); }
        if (this.tick == 5) { spawn(prefabs.start, at: vec3(0.0, 0.0, 4.0)); }
        if (this.tick == 7) { world.all(SpawnPoint).pop(); }
        this.seen = "";
        for (point in world.all(SpawnPoint)) {
            this.seen += $"{point.entity.name}{point.team == Team.blue ? "+" : ""}{point.wait} ";
        }
        this.none = world.all(Unused).length;
        this.tagged = "";
        for (one in world.query(player)) { this.tagged += $"{one.name}{crate in one.tags ? "+" : ""} "; }
    }
}"#;
    let scene = "entity Probe { Probe probe {} }
        entity North { tags: [player, crate], SpawnPoint point { team: blue } }
        entity Yard { entity South { tags: [player], SpawnPoint point { wait: 7 } } }
        entity Box { tags: [crate] }";
    let mut files = Files::scene(SCRIPT, scene);
    files.0.insert("prefabs/start.prefab.hor".into(), b"prefab 3d\nentity Start { SpawnPoint point { wait: 4 } }".to_vec());
    let mut games = vec![boot(&files, "scenes/Main.scene.hor", on_the_vm)];
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    games.push(boot_compiled(&files));
    for mut game in games {
        game.host.record_history(60);
        let run = |game: &mut Game| {
            let step = |_| {
                game.step();
                assert_eq!((game.number("none"), game.host.take_output().as_str()), (0.0, ""));
                game.text("seen")
            };
            (0..7).map(step).collect::<Vec<_>>()
        };
        game.step();
        let seen = run(&mut game);
        assert_eq!(game.text("tagged"), "South ");
        assert_eq!(seen[0], "North+2 South7 ");
        assert_eq!(seen[2], "South7 ", "after one is destroyed");
        assert_eq!(seen[4], "South7 Start4 ", "after one is spawned");
        assert_eq!(seen[6], "South7 Start4 ", "after a script took one out of its list");
        game.host.rewind_to_tick(&mut game.world, 1).unwrap();
        assert_eq!(run(&mut game), seen, "after going back");
    }
}

/// `on ready` runs at the end of the tick that spawns an entity, before physics has a body for it.
#[test]
fn a_spawned_body_takes_what_on_ready_gives_it() {
    const SCRIPT: &str = "behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 {
            spawn(prefabs.ball, at: vec3(0, 5, 0));
            spawn(prefabs.stone, at: vec3(0, 8, 0));
            spawn(prefabs.walker, at: vec3(0, 11, 0));
            spawn(prefabs.figure, at: vec3(0, 0, 20));
        }
    }
}
behaviour Thrown { on ready { me.body.velocity = vec3(6.0, 0.0, 0.0); } }
behaviour Kicked { on ready { me.body.apply_impulse(vec3(12.0, 0.0, 0.0)); } }
behaviour Limp { on ready { me.ragdoll.active = true; me.ragdoll.apply_impulse(vec3(0.0, 0.0, 200.0)); } }";
    let mut files = Files::scene(SCRIPT, "entity Probe { Probe probe {} }");
    for (name, entity) in [
        ("ball", "Ball { Thrown thrown {}, RigidBody3D body { gravity_scale: 0 }, Collider3D hull { shape: sphere, radius: 0.25 } }"),
        ("stone", "Stone { Kicked kicked {}, RigidBody3D body { gravity_scale: 0, mass: 2 }, Collider3D hull { shape: sphere, radius: 0.25 } }"),
        ("walker", "Walker { Thrown thrown {}, CharacterBody3D body {}, Collider3D hull { shape: capsule, radius: 0.3, height: 1.8 } }"),
        ("figure", "Figure { Limp limp {}, Mesh3D mesh { asset: \"assets/models/doll.glb\" }, Animator3D animator {}, Ragdoll3D ragdoll {} }"),
    ] {
        files.0.insert(format!("prefabs/{name}.prefab.hor"), format!("prefab 3d\nentity {entity}").into_bytes());
    }
    let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
    let model = AssetPath::new("assets/models/doll.glb");
    (0..5).for_each(|_| game.step());
    // The model of the figure comes later, and until then it keeps its push.
    provide_rig(&mut game.world, &model, Some(&Arc::new(doll())));
    (0..57).for_each(|_| game.step());
    for name in ["Ball", "Stone", "Walker"] {
        let x = game.at(name).x;
        assert!((5.5..6.5).contains(&x), "{name} has gone {x} m in a second");
    }
    let mut parts = vec![];
    let figure = game.entity("Figure");
    assert!(game.world.resources.get::<Physics3D>().unwrap().ragdoll(figure, &mut parts), "it is limp");
    assert!(parts[0].position.z > 20.3, "{:?}", parts[0]);
}

/// `me.Left.Hat` is the way down to an entity, `nodes.Hat` finds a name that is there once. Both cost what a field
/// costs, and both follow a game that renames, moves, makes and destroys.
#[test]
fn a_script_finds_what_is_below_its_entity_by_name_and_by_its_way() {
    const SCRIPT: &str = r#"behaviour Probe {
    var seen: text = "";
    var ask: bool = false;
    on ready { this.look(); }
    on fixed_tick(dt) { this.look(); if (this.ask) this.seen = nodes.Hat.name; }
    func look() {
        let left = try me.Left.Hat.position.x else 0;
        let right = try nodes.Right.Hat.position.x else 0;
        let alone = try nodes.Hat.position.x else 0;
        let part = try nodes.Right.eye.fov else 0;
        let scenes = try scene.Probe.Left.Hat.position.x else 0;
        this.seen = $"{left} {right} {alone} {part} {scenes}";
    }
}"#;
    let mut game = Game::new(
        SCRIPT,
        "entity Probe { Probe probe {},
            entity Left { entity Hat { position: (1, 0, 0) } },
            entity Right { Camera3D eye { fov: 40deg }, entity Hat { position: (2, 0, 0) } } }",
    );
    // A scene can't have two things of one name in one place, and a game that goes on can.
    let eye = game.world.spawn("eye");
    let right = game.entity("Right");
    game.world.set_parent(eye, Some(right)).unwrap();
    game.step();
    assert_eq!(game.text("seen"), "1 2 0 40deg 1", "a name that is there twice is none, and a component wins");
    let [left, right, probe] = ["Left", "Right", "Probe"].map(|name| game.entity(name));
    let hats = [left, right].map(|hand| game.world.children_of(hand).unwrap()[0]);

    game.world.entity_mut(hats[0]).unwrap().name = "Cap".into();
    game.step();
    assert_eq!(game.text("seen"), "0 2 2 40deg 0", "after a new name");
    game.world.entity_mut(hats[0]).unwrap().name = "Hat".into();
    game.world.set_parent(hats[1], Some(left)).unwrap();
    game.step();
    assert_eq!(game.text("seen"), "0 0 0 40deg 0", "two in one place");
    game.world.destroy(hats[0]);
    game.step();
    assert_eq!(game.text("seen"), "2 0 2 40deg 2", "after one of them is gone");
    game.world.set_parent(left, None).unwrap();
    game.step();
    assert_eq!(game.text("seen"), "0 0 0 40deg 0", "after it left with its hand");

    // What a script gets that asks for one of several.
    game.world.set_parent(left, Some(probe)).unwrap();
    let hat = game.world.spawn("Hat");
    game.world.set_parent(hat, Some(right)).unwrap();
    game.host.set_script_field(probe, "probe", "ask", &Value::Bool(true)).unwrap();
    let fault = game.host.fixed_tick(&mut game.world, DT, &TickInput::default()).unwrap_err();
    let why = "2 child entities are named 'Hat'. Use `me.Left.Hat` or `me.Right.Hat`";
    assert!(fault.message.contains(why), "{}", fault.message);
}

/// The host does not look at a component again that says so, see `Component::stays_as_it_is`. Every one there is gets
/// its turns here, so a new one that says it and does something all the same is found.
#[test]
fn a_component_that_says_it_stays_as_it_is_does() {
    let registry = Registry::standard();
    let mut stay = Vec::new();
    for component in registry.components() {
        let name = component.short_name;
        let space = if name.ends_with("3D") { "3d" } else { "2d" };
        let (mut world, _) = load(&registry, &format!("scene {space}\nentity It {{ {name} part {{}} }}"));
        let Some(it) = world.find("It") else { panic!("{name}") };
        // As it is made, and with something else in every property that takes it.
        for changed in [false, true] {
            let read = |world: &World| registry.read_component(world, it, &component.full_name);
            if changed {
                for (property, value) in read(&world).unwrap_or_default() {
                    let value = match value {
                        Value::Number(n) => Value::Number(n + 1.0),
                        Value::Measure(n, unit) => Value::Measure(n + 1.0, unit),
                        Value::Vector(v) => Value::Vector(v.iter().map(|n| n + 1.0).collect()),
                        Value::Bool(b) if property != "enabled" => Value::Bool(!b),
                        _ => continue,
                    };
                    let _ = registry.set_property(&mut world, it, &component.full_name, &property, &value);
                }
            }
            world.initialize_all();
            let look = |world: &World| (read(world), world.world_matrix(it), world.transform(it));
            for _ in 0..5 {
                let before = (world.changed(it), look(&world));
                world.fixed_update(DT);
                world.update(DT);
                if world.changed(it) == before.0 {
                    assert_eq!(look(&world), before.1, "{name}");
                    stay.push(name.clone());
                }
            }
        }
    }
    for name in ["PrototypeBlock3D", "Mesh3D", "Collider3D", "Light2D", "Hurtbox2D"] {
        assert!(stay.contains(&name.to_owned()), "{name} is looked at in every tick: {stay:?}");
    }
}

/// The controller is all machine code, and gives bit for bit what the VM gives.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn the_character_controller_plays_the_same_on_every_tier() {
    use horizon::gameplay::build_native_image_for;

    let files = Files::course();
    let build = build_native_image_for(&files.project()).unwrap();
    let script: Vec<_> = build.functions.iter().filter(|f| f.path.ends_with("CharacterController3D.hor")).collect();
    // What runs once, when the game starts and when a character is made.
    let once = ["<init>", "CharacterController3D"];
    let left: Vec<_> = script.iter().filter(|f| f.fallback.is_some() && !once.contains(&&*f.name)).collect();
    assert!(script.len() >= 8 && left.is_empty(), "{left:#?}");

    let from_image = |project, assets| GameplayHost::for_project_with_image(project, assets, &build.image).unwrap();
    let mut aot = boot(&files, COURSE, from_image);
    assert!(matches!(aot.host.tier(), ScriptTier::Native { .. }), "{}", aot.host.tier());
    let start = aot.world.snapshot(aot.host.codecs()).unwrap();
    let from_aot = course("AOT", &mut aot, &start);
    walks_the_course(&from_aot);

    // The others play in the same world, one after the other.
    let play_layer = |name: &str, host: GameplayHost, world: World| {
        let mut game = Game { host, world };
        let run = course(name, &mut game, &start);
        same(name, 1, &from_aot, &run);
        game.world
    };
    let vm = on_the_vm(files.project(), Some(files.assets(COURSE)));
    let world = play_layer("VM", vm, aot.world);
    let mut jit = from_image(files.project(), Some(files.assets(COURSE)));
    let module = hidl_native::JitModule::compile(jit.vm().shared_program().clone()).unwrap();
    assert!(module.install(jit.vm_mut()));
    play_layer("JIT", jit, world);
}

/// An image of an engine with another ABI is made again, and the game runs on machine code all the same.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[test]
fn an_image_of_another_abi_is_made_again() {
    let files = Files::course();
    let build = horizon::gameplay::build_native_image_for(&files.project()).unwrap();
    // As the engine before this one made it: the fingerprint of its ABI, under a digest of what follows.
    let mut old = build.image.clone();
    old[16..24].copy_from_slice(&hidl_native::rt::fingerprint(2).to_le_bytes());
    let digest = old[16..].iter().fold(0xcbf2_9ce4_8422_2325_u64, |digest, byte| {
        (digest ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    old[8..16].copy_from_slice(&digest.to_le_bytes());
    let game = boot(&files, COURSE, |project, assets| {
        GameplayHost::for_project_with_image(project, assets, &old).unwrap()
    });
    assert!(matches!(game.host.tier(), ScriptTier::Native { .. }), "{}", game.host.tier());
    let (why, image) = game.host.rebuilt_image().expect("it was made again");
    assert!(why.contains("different version of hidl"), "{why}");
    assert_eq!(image, build.image);
}

/// The capsule alone is what a character is to rays, triggers and whatever falls on it. A part of its body that has a
/// shape for hits is found by rays that ask for it, and is in nobody's way.
#[test]
fn a_character_is_its_capsule_and_parts_can_have_shapes_for_hits() {
    let mut files = Files::course();
    let mut change = |path: &str, from: &str, to: &str| {
        let text = String::from_utf8(files.0[path].clone()).unwrap();
        assert!(text.contains(from), "{path} has no {from:?}");
        files.0.insert(path.into(), text.replacen(from, to, 1).into_bytes());
    };
    change("project.hor", "camera_blockers]", "camera_blockers, hits]");
    // Larger than a head, so that the ball would lie on it if it could.
    let head = "entity Head {\n      Collider3D hit { shape: sphere, radius: 1, layer: hits, mask: [] },\n";
    change("prefabs/character_controller_3d.prefab.hor", "entity Head {\n", head);
    let script = r#"namespace SolsticeCitadel;
behaviour Probe {
    var seen: text = "";
    var log: text = "";
    var depth: float = 0.0;
    func look(x: float, layer: dynamic) {
        let hit = physics3d.raycast(vec3(x, 1.12, -4.0), vec3(0.0, 0.0, 1.0), 9.0, layer);
        this.seen = this.seen + (hit == null ? "nothing" : hit.entity.name) + " ";
        if (hit != null) this.depth = hit.distance;
    }
    on fixed_tick(dt) {
        this.seen = "";
        this.look(0.0, "hits");
        this.look(0.0, "world");
        // At the middle of an arm, which sticks out of the capsule by a hand.
        this.look(0.36, ["world", "actors"]);
        this.look(0.3, ["world", "actors"]);
        this.look(0.0, "actors");
    }
    func on_contact(contact: dynamic) { this.log = this.log + (contact.began ? "+" : "-") + contact.entity.name + " "; }
}"#;
    files.0.insert("scripts/Probe.hor".into(), script.into());
    let scene = "scene 3d
entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (40, 1, 40) } }
entity Front : prefabs.character_controller_3d { }
entity Behind : prefabs.character_controller_3d { position: (0, 0, 2) }
entity Ball { position: (0.7, 5, 0), RigidBody3D body {}, Collider3D hull { shape: sphere, radius: 0.2 } }
entity Probe { position: (0, 1, -0.6), Probe probe {}, Collider3D zone { sensor: true, size: (0.8, 0.5, 1) } }
";
    files.0.insert("scenes/Hits.scene.hor".into(), scene.into());
    let mut game = boot(&files, "scenes/Hits.scene.hor", on_the_vm);
    for _ in 0..90 {
        game.step();
    }
    assert_eq!(game.text("seen"), "Head nothing nothing Front Front ");
    assert!((game.number("depth") - 3.65).abs() < 0.01, "the capsule's front: {}", game.number("depth"));
    assert_eq!(game.text("log"), "+Front ");
    assert!((game.at("Ball").y - 0.2).abs() < 0.02, "the ball lies on the floor: {}", game.at("Ball"));
    // The one behind stands in the middle of the front one's camera arm, and doesn't shorten it.
    let physics = game.world.resources.get::<Physics3D>().unwrap();
    let arms: Vec<_> = game.world.iter().filter_map(|(id, _)| physics.arm_length(id)).collect();
    assert_eq!(arms, [4.0, 4.0]);
}

/// The player plays a 3D project folder, and the same again after a rewind.
#[test]
fn the_player_runs_a_3d_project() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/gameplay3d_fixture");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .args(["--project", root.to_str().unwrap(), "--headless-ticks", "40", "--verify-replay", "30"])
        .output()
        .unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success() && stderr.is_empty(), "{stdout}\n{stderr}");
    assert!(stdout.contains("replay verified") && stdout.contains("ran 40 headless ticks"), "{stdout}");
}

/// Everything the host does in a tick, with every 3D component and with bodies on the move. The step of the
/// physics is not the host's: it is counted apart, and only printed.
#[cfg(feature = "allocation-counts")]
#[test]
#[ignore = "counts allocations and is known to fail: 130 in ten ticks, as with release 17"]
fn a_steady_3d_tick_does_not_allocate() {
    let mut scene = String::from(FLOOR);
    for index in 0..100 {
        let _ = writeln!(scene, "entity P{index} {{ position: ({index}, 9, 0), Probe probe {{}}, Material3D paint {{}} }}");
        let _ = writeln!(scene, "entity B{index} {{ position: ({}, 90, 20), RigidBody3D body {{ angular_velocity: (0, 1, 0) }}, Collider3D hull {{}} }}", index * 3);
        let _ = writeln!(scene, "entity C{index} {{ position: ({index}, 9, 9), CharacterBody3D body {{}}, Collider3D hull {{}} }}");
    }
    for (index, component) in components_here().iter().enumerate() {
        let _ = writeln!(scene, "entity K{index} {{ position: ({index}, 0, 40), {} it {{}} }}", component.name);
    }
    let mut game = Game::new("behaviour Probe { on fixed_tick(dt) {} }", &scene);
    let input = TickInput::default();
    for _ in 0..60 {
        game.step_with(&input);
    }
    let count = |work: &mut dyn FnMut()| horizon::measure_thread_allocations(work).unwrap().count;
    let (mut host, mut step) = (0, 0);
    for _ in 0..10 {
        host += count(&mut || {
            game.host.begin_tick(&mut game.world, &input).unwrap();
            game.host.fixed_tick(&mut game.world, DT, &input).unwrap();
        });
        step += count(&mut || game.world.fixed_update(DT));
        host += count(&mut || {
            game.world.capture_transforms();
            game.host.end_tick(&mut game.world, DT).unwrap();
        });
    }
    let fallen = game.at("B0");
    assert!(fallen.y < 89.0, "{fallen}");
    println!("allocations in 10 ticks of 315 entities: the host {host}, the step of the world {step}");
    assert_eq!(host, 0);
}

/// The controller in Rust, as a game without scripts would have it: it works on the components themselves.
struct RustController {
    body: EntityId,
    pivot: EntityId,
    mannequin: EntityId,
    yaw: f32,
    pitch: f32,
    since_floor: i64,
    since_press: i64,
    crouching: bool,
}

impl RustController {
    fn new(world: &World, body: EntityId) -> Self {
        let child = |name: &str| {
            let named = |id: &EntityId| world.entity(*id).unwrap().name == name;
            world.iter().map(|(id, _)| id).find(|id| world.parent_of(*id).flatten() == Some(body) && named(id)).unwrap()
        };
        let turned = world.entity(body).unwrap().transform3d().unwrap().rotation;
        Self {
            body,
            pivot: child("Pivot"),
            mannequin: child("Mannequin"),
            yaw: hidl_std::spatial::quat_to_euler(turned.to_array())[1],
            pitch: -12.0,
            since_floor: 99,
            since_press: 99,
            crouching: false,
        }
    }

    fn fixed_tick(&mut self, world: &mut World, input: &TickInput, dt: f32) {
        use hidl_std::spatial::{quat_from_euler, quat_look_at, quat_rotate, rotate_toward};
        use horizon::{glam::Quat, physics3d::{CharacterBody3D, Collider3D}};

        let action = |name: &str| input.actions.iter().find(|action| action.0 == name);
        let axis = |name: &str| action(name).map_or(0.0, |action| action.1);
        let held = |name: &str| action(name).is_some_and(|action| action.2);
        let pressed = |name: &str| action(name).is_some_and(|action| action.3);
        fn toward(now: f32, to: f32, by: f32) -> f32 {
            if (to - now).abs() <= by { to } else { now + (to - now).signum() * by }
        }

        self.yaw -= axis("look_x") * 0.12;
        self.pitch = (self.pitch + axis("look_y") * 0.12 * -1.0).clamp(-85.0, 85.0);

        let mut wanted = held("crouch");
        if self.crouching && !wanted {
            let feet = Vec3::from(world.world_matrix(self.body).unwrap().translation);
            let physics = world.resources.get::<Physics3D>().unwrap();
            // Its own layer is another one than that of the world.
            let world = horizon::physics3d::Filter { mask: 1, ..Default::default() };
            wanted = physics.raycast(feet + Vec3::Y * 1.1, Vec3::Y, 1.8 - 1.1, world).is_some();
        }
        self.crouching = wanted;
        let hull = world.get_mut::<Collider3D>(self.body).unwrap();
        hull.height = toward(hull.height, if wanted { 1.1 } else { 1.8 }, 6.0 * dt);
        hull.offset = Vec3::new(0.0, hull.height * 0.5, 0.0);
        let height = hull.height;
        let pivot = world.entity_mut(self.pivot).unwrap().transform3d_mut().unwrap();
        pivot.rotation = Quat::from_array(quat_from_euler([self.pitch, self.yaw, 0.0]));
        pivot.position = Vec3::new(0.0, height - 0.15, 0.0);

        let mut wish = Vec3::new(axis("move_x"), 0.0, -axis("move_y"));
        let asked = wish.length();
        if asked > 1.0 {
            wish /= asked;
        }
        let wish = Vec3::from(quat_rotate(quat_from_euler([0.0, self.yaw, 0.0]), wish.into()));
        let speed = if self.crouching { 2.2 } else if held("sprint") { 7.5 } else { 4.5 };

        let physics = world.resources.get_mut::<Physics3D>().unwrap();
        let grounded = physics.character(self.body).unwrap_or_default().on_floor;
        self.since_floor = if grounded { 0 } else { self.since_floor + 1 };
        self.since_press = if pressed("jump") { 0 } else { self.since_press + 1 };
        let jumps = self.since_press <= 7 && self.since_floor <= 6;
        if jumps {
            (self.since_press, self.since_floor) = (99, 99);
            physics.leave_floor(self.body);
        }
        let rate = match (grounded, asked > 0.05) {
            (true, true) => 48.0,
            (true, false) => 60.0,
            (false, _) => 14.0,
        };
        let velocity = &mut world.get_mut::<CharacterBody3D>(self.body).unwrap().velocity;
        velocity.x = toward(velocity.x, wish.x * speed, rate * dt);
        velocity.z = toward(velocity.z, wish.z * speed, rate * dt);
        if jumps {
            velocity.y = (2.0f32 * 22.0 * 1.2).sqrt();
        } else if grounded {
            velocity.y = 0.0;
        } else {
            velocity.y -= 22.0 * dt;
            if velocity.y > 0.0 && !held("jump") {
                velocity.y -= 22.0 * dt;
            }
        }

        if asked > 0.05 {
            let facing = quat_look_at([0.0; 3], wish.into(), [0.0, 1.0, 0.0]);
            let mannequin = world.entity_mut(self.mannequin).unwrap().transform3d_mut().unwrap();
            mannequin.rotation = Quat::from_array(rotate_toward(mannequin.rotation.to_array(), facing, 720.0 * dt));
        }
    }
}

/// The one the scripts are measured against does the same as they do.
#[test]
fn the_controller_in_rust_walks_the_course_like_the_script() {
    let files = Files::course();
    let mut script = boot(&files, COURSE, on_the_vm);
    let mut rust = boot(&files, COURSE, on_the_vm).world;
    Physics3D::tick(&mut rust, 0.0);
    let hero = rust.find("Hero").unwrap();
    let mut controller = RustController::new(&rust, hero);
    let mut walked = Vec::new();
    for tick in 1..=TICKS {
        let input = play(tick);
        script.step_with(&input);
        controller.fixed_tick(&mut rust, &input, DT);
        rust.fixed_update(DT);
        rust.capture_transforms();
        let at = Vec3::from(rust.world_matrix(hero).unwrap().translation);
        assert!(at.distance(script.at("Hero")) < 0.002, "tick {tick}: {at} and {}", script.at("Hero"));
        walked.push((at, String::new()));
    }
    walks_the_course(&walked);
}

/// What a tick of the controller costs on every tier and in Rust, split into the script with what it calls, the
/// copying between the world and what scripts see of it, and the step of the physics. Run it in release:
/// `cargo test --release --features nanite --test gameplay3d_runtime -- --ignored --nocapture the_cost`.
/// "DEV" is a game started from its sources, as while it is being worked on. `PROF=DEV` runs one tier alone and
/// `TICKS=100000` for longer, for a profiler.
/// The character of the course, which the measurements take out to put in their own.
const HERO: &str = "entity Hero: prefabs.character_controller_3d {\n    position: (0, 0.05, 4),\n}";

#[test]
#[ignore = "a measurement"]
fn the_cost_of_a_controller_tick() {
    use std::time::{Duration, Instant};

    const HEROES: usize = 32;
    let mut files = Files::course();
    let scene = String::from_utf8(files.0[COURSE].clone()).unwrap();
    assert!(scene.contains(HERO));
    let many: String = (0..HEROES)
        .map(|i| format!("entity Hero{i}: prefabs.character_controller_3d {{ position: ({}, 0.05, {}) }}\n", i % 8 - 4, 4 + i / 8))
        .collect();
    let empty = scene.replace(HERO, "");
    files.0.insert(COURSE.into(), format!("{empty}{many}").into_bytes());
    let developed = |project, assets| {
        let mut host = GameplayHost::for_project(project, assets).unwrap();
        assert!(host.vm_mut().await_native(Duration::from_secs(60)));
        host
    };
    let only = std::env::var("PROF").ok();
    let wanted = |tier: &str| only.as_ref().is_none_or(|only| only == tier);
    let ticks = std::env::var("TICKS").map_or(600, |ticks| ticks.parse().unwrap());
    let each = |time: Duration| time.as_secs_f64() * 1e6 / HEROES as f64;
    let show = |tier: &str, times: &mut Vec<[f64; 3]>| {
        let mut middle = |at: usize| {
            times.sort_by(|a, b| a[at].total_cmp(&b[at]));
            times[times.len() / 2][at]
        };
        let [script, copying, physics] = [middle(0), middle(1), middle(2)];
        println!("{tier:4}: script {script:5.2}, copying {copying:5.2}, physics {physics:5.2} us per character and tick");
    };

    let mut games = vec![("VM", boot(&files, COURSE, on_the_vm)), ("DEV", boot(&files, COURSE, developed))];
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        let build = horizon::gameplay::build_native_image_for(&files.project()).unwrap();
        let from_image =
            |project, assets| GameplayHost::for_project_with_image(project, assets, &build.image).unwrap();
        let mut jit = boot(&files, COURSE, from_image);
        let program = jit.host.vm().shared_program().clone();
        assert!(hidl_native::JitModule::compile(program).unwrap().install(jit.host.vm_mut()));
        games.extend([("JIT", jit), ("AOT", boot(&files, COURSE, from_image))]);
    }
    for (tier, mut game) in games.into_iter().filter(|(tier, _)| wanted(tier)) {
        let mut times = Vec::new();
        for tick in 1..=ticks {
            let input = play(tick % 240);
            game.host.begin_tick(&mut game.world, &input).unwrap();
            game.host.take_script_time();
            let start = Instant::now();
            game.host.fixed_tick(&mut game.world, DT, &input).unwrap();
            let (all, script) = (start.elapsed(), game.host.take_script_time());
            let start = Instant::now();
            game.world.fixed_update(DT);
            let physics = start.elapsed();
            game.world.capture_transforms();
            game.host.end_tick(&mut game.world, DT).unwrap();
            if tick > 60 {
                times.push([each(script), each(all - script), each(physics)]);
            }
        }
        show(tier, &mut times);
    }
    if wanted("RUST") {
        let mut world = boot(&files, COURSE, on_the_vm).world;
        Physics3D::tick(&mut world, 0.0);
        let heroes = (0..HEROES).map(|i| world.find(&format!("Hero{i}")).unwrap());
        let mut heroes: Vec<_> = heroes.map(|hero| RustController::new(&world, hero)).collect();
        let mut times = Vec::new();
        for tick in 1..=ticks {
            let input = play(tick % 240);
            let start = Instant::now();
            for hero in &mut heroes {
                hero.fixed_tick(&mut world, &input, DT);
            }
            let script = start.elapsed();
            let start = Instant::now();
            world.fixed_update(DT);
            let physics = start.elapsed();
            world.capture_transforms();
            if tick > 60 {
                times.push([each(script), 0.0, each(physics)]);
            }
        }
        show("RUST", &mut times);
    }
}

/// What the scripts of a game of ordinary size cost per tick, each kind alone and all together: 100 characters with
/// the controller, 200 enemies that hunt one of them or flee, and 50 guards whose routine waits between two steps.
/// `PROF=all` runs one of them alone while it is developed, and `TICKS=10000` for longer, for a profiler.
#[test]
#[ignore = "a measurement"]
fn the_cost_of_a_game_of_ordinary_size() {
    use std::time::{Duration, Instant};

    const SCRIPT: &str = "union Mood { hunt, flee(ticks: int, speed: f32), rest(ticks: int) }
behaviour Enemy(speed: f32 = 3.0) {
    var health: int = 100;
    var mood: Mood = Mood.hunt;
    on fixed_tick(dt) {
        let way = scene.Hero0.position - me.position;
        let far = way.x * way.x + way.z * way.z;
        match mood {
            flee(ticks, speed) => {
                me.position = me.position - way * (speed * dt / sqrt(far + 0.01));
                mood = ticks > 1 ? Mood.flee(ticks - 1, speed) : Mood.rest(20);
            },
            rest(ticks) => { health += 1; mood = ticks > 1 ? Mood.rest(ticks - 1) : Mood.hunt; },
            _ => {
                if (far < 2.0) { health -= 20; mood = Mood.flee(40, this.speed * 2.0); }
                else { me.position = me.position + way * (this.speed * dt / sqrt(far)); }
            }
        }
    }
}
behaviour Guard {
    var steps: int = 0;
    on ready {
        while (true) {
            me.position = me.position + vec3(steps % 20 < 10 ? 0.1 : -0.1, 0.0, 0.0);
            steps += 1;
            await 6fr;
        }
    }
}";
    let files = |(heroes, apart): (usize, f32), enemies: usize, guards: usize| {
        let mut files = Files::course();
        let scene = String::from_utf8(files.0[COURSE].clone()).unwrap();
        assert!(scene.contains(HERO));
        let mut scene = scene.replace(HERO, "").replace("size: (24, 0.2, 24)", "size: (160, 0.2, 160)");
        // The enemies always have somebody to hunt.
        if heroes == 0 {
            scene += "entity Hero0 { position: (0, 0.05, 4) }\n";
        }
        for i in 0..heroes {
            let (x, z) = (((i % 10) as f32 - 4.5) * apart, 4.0 + (i / 10) as f32 * apart);
            // Without a distance six of ten stand in the same place, and have to get out of each other.
            let at = if apart > 0.0 { format!("{x}, 0.05, {z}") } else { format!("{}, 0.05, {}", (i % 10).saturating_sub(5), 4 + i / 10) };
            scene += &format!("entity Hero{i}: prefabs.character_controller_3d {{ position: ({at}) }}\n");
        }
        for i in 0..enemies {
            scene += &format!("entity Enemy{i} {{ position: ({}, 0, {}), Enemy enemy {{ speed: {} }} }}\n", i % 20, 10 + i / 20, 2 + i % 3);
        }
        for i in 0..guards {
            scene += &format!("entity Guard{i} {{ position: ({i}, 0, -5), Guard guard {{}} }}\n");
        }
        files.0.insert(COURSE.into(), scene.into_bytes());
        files.0.insert("scripts/Crowd.hor".into(), SCRIPT.as_bytes().to_vec());
        files
    };
    let kinds = [
        ("nobody", (0, 1.0), 0, 0),
        ("100 characters", (100, 1.0), 0, 0),
        ("6 m apart", (100, 6.0), 0, 0),
        ("in one place", (100, 0.0), 0, 0),
        ("200 enemies", (0, 1.0), 200, 0),
        ("50 guards", (0, 1.0), 0, 50),
        ("all", (100, 1.0), 200, 50),
    ];
    let only = std::env::var("PROF").ok();
    let ticks = std::env::var("TICKS").map_or(600, |ticks| ticks.parse().unwrap());
    let kinds = kinds.into_iter().filter(|(name, ..)| only.as_ref().is_none_or(|only| only == name));
    for (name, heroes, enemies, guards) in kinds {
        let files = files(heroes, enemies, guards);
        let developed = |project, assets| {
            let mut host = GameplayHost::for_project(project, assets).unwrap();
            assert!(host.vm_mut().await_native(Duration::from_secs(60)));
            host
        };
        let mut games = vec![("DEV", boot(&files, COURSE, developed))];
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if only.is_none() {
            let build = horizon::gameplay::build_native_image_for(&files.project()).unwrap();
            let from_image =
                |project, assets| GameplayHost::for_project_with_image(project, assets, &build.image).unwrap();
            games.push(("AOT", boot(&files, COURSE, from_image)));
        }
        for (tier, mut game) in games {
            let mut times = Vec::new();
            for tick in 1..=ticks {
                let input = play(tick % 240);
                let start = Instant::now();
                game.host.begin_tick(&mut game.world, &input).unwrap();
                game.host.fixed_tick(&mut game.world, DT, &input).unwrap();
                let scripts = start.elapsed();
                let start = Instant::now();
                game.world.fixed_update(DT);
                let physics = start.elapsed();
                game.world.capture_transforms();
                let start = Instant::now();
                game.host.end_tick(&mut game.world, DT).unwrap();
                if tick > 60 {
                    times.push([scripts + start.elapsed(), physics].map(|time| time.as_secs_f64() * 1e6));
                }
            }
            let mut middle = |at: usize, part: usize| {
                times.sort_by(|a, b| a[at].total_cmp(&b[at]));
                times[times.len() * part / 100][at]
            };
            println!(
                "{tier} {name:14}: scripts {:7.1} us per tick, {:7.1} in the worst of 100, physics {:7.1}",
                middle(0, 50), middle(0, 99), middle(1, 50)
            );
        }
    }
}

/// How much of the controller machine code leaves to the rules of the interpreter, which happens where the
/// compiler knows no type. All of it is reading and writing what the host shows.
#[test]
fn the_controller_calculates_with_types() {
    let game = boot(&Files::course(), COURSE, on_the_vm);
    let program = game.host.vm().program();
    let plan = hidl_native::plan::ModulePlan::new(program);
    let mut left = BTreeMap::<String, usize>::new();
    let mut all = 0;
    for (id, function) in program.mir().functions.iter() {
        let entry = &program.bytecode()[id.0 as usize];
        if !entry.path.ends_with("CharacterController3D.hor") {
            continue;
        }
        let Some(plan) = plan.functions.get(&id) else { continue };
        all += function.insts.values().count();
        for &inst in &plan.dynamic {
            let op = format!("{:?}", function.insts[inst].op);
            let op = op.split(['(', ' ', '{']).next().unwrap().to_owned();
            *left.entry(op).or_default() += 1;
        }
    }
    println!("{} of {all} operations: {left:?}", left.values().sum::<usize>());
    // The one calculation asks whether a ray hit anything.
    let calculations = ["Binary", "Unary"].iter().filter_map(|op| left.get(*op)).sum::<usize>();
    assert!(all > 400 && calculations <= 1, "{left:?}");
}

/// Whoever goes back may play on from the very tick in which a figure falls or gets up, and that is kept as a whole then.
///
/// Each tick to play on from means 300 ways back and seven seconds, so the ticks are shared out over tests side by side.
macro_rules! a_figure_that_falls_is_as_it_was_in_every_tick {
    ($($name:ident: $share:literal,)+) => {
        /// How many share them.
        const SHARES: usize = [$($share),+].len();
        $(#[test]
        fn $name() {
            a_figure_that_falls_is_as_it_was($share);
        })+
    };
}
a_figure_that_falls_is_as_it_was_in_every_tick! {
    a_figure_that_falls_is_as_it_was_in_every_tick_1: 0,
    a_figure_that_falls_is_as_it_was_in_every_tick_2: 1,
    a_figure_that_falls_is_as_it_was_in_every_tick_3: 2,
    a_figure_that_falls_is_as_it_was_in_every_tick_4: 3,
    a_figure_that_falls_is_as_it_was_in_every_tick_5: 4,
    a_figure_that_falls_is_as_it_was_in_every_tick_6: 5,
}

fn a_figure_that_falls_is_as_it_was(share: usize) {
    const TICKS: u64 = 300;
    let script = "behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        let ragdoll = nodes.Model.ragdoll;
        if this.tick == 5 { ragdoll.active = true; ragdoll.apply_impulse(vec3(0.0, 0.0, 40.0)); }
        if ragdoll.state == lying { ragdoll.active = false; }
    }
}";
    let scene = "entity Probe { Probe probe {}, entity Model {
            Mesh3D mesh { asset: \"assets/models/doll.glb\" }, Animator3D animator {}, Ragdoll3D ragdoll { fade: 0.2 },
         } }
         entity Crate { position: (0.3, 2.5, 0.5), RigidBody3D body {}, Collider3D hull { shape: box, size: (0.5, 0.5, 0.5) } }
         entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (30, 1, 30) } }";
    let mut game = Game::new(script, scene);
    provide_rig(&mut game.world, &AssetPath::new("assets/models/doll.glb"), Some(&Arc::new(doll())));
    game.host.record_history(600);
    let state = |game: &Game| game.world.get::<Ragdoll3D>(game.entity("Model")).unwrap().state();
    let (mut was, mut changes) = (vec![game.state()], vec![]);
    for tick in 1..=TICKS {
        let before = state(&game);
        game.step();
        if state(&game) != before {
            changes.push(tick);
        }
        was.push(game.state());
    }
    assert!(changes.len() >= 3, "it falls, lies and gets up: {changes:?}");
    let mut starts: Vec<u64> = changes.iter().flat_map(|tick| [tick - 1, *tick, tick + 1]).collect();
    starts.sort_unstable();
    starts.dedup();
    for from in std::iter::once(TICKS).chain(starts).skip(share).step_by(SHARES) {
        game.host.rewind_to_tick(&mut game.world, from).unwrap();
        (from..TICKS).for_each(|_| game.step());
        for number in 1..=TICKS {
            let tick = 1 + number * 211 % TICKS;
            game.host.rewind_to_tick(&mut game.world, tick).unwrap();
            let status = game.host.time_travel_status();
            let kept = game.host.whole_ticks();
            assert_eq!(game.host.tick(), tick, "played on from {from}, differs {:?}, whole {kept:?}: {}", status.differs, game.host.take_output());
            assert!(game.state() == was[tick as usize], "played on from {from}, tick {tick} is another one, whole {kept:?}");
        }
    }
}
