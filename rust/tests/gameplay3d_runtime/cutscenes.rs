//! `cutscene.play` with figures that walk, and `show` and `look_at` of a `Camera3D`.
use horizon::components3d::{CameraFade3D, SeenView3D};

use super::*;

const SET: &str = "
entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (24, 1, 24) } }
entity Ground { position: (0, 2, 0), NavMesh3D nav_mesh { size: (24, 8, 24) } }
entity Probe { Probe probe {} }
entity Wolf {
    position: (-4, 0, 4),
    CharacterBody3D body {},
    Collider3D hull { shape: capsule, radius: 0.35, height: 1.8, offset: (0, 0.9, 0) },
    NavMeshAgent3D agent {},
}
entity Near { position: (0, 2, 10), Camera3D camera { fov: 60deg } }
entity Far { position: (10, 4, 0), Camera3D camera { active: false, fov: 30deg } }";

/// A script that counts the ticks and does `body` in each. Its cutscene shows how the wolf arrives.
fn script(body: &str) -> String {
    format!(
        r#"behaviour Probe {{
    var tick: int = 0;
    var said: text = "";
    on fixed_tick(dt) {{ this.tick += 1; {body} }}
    async func begin() {{
        let was_through = await cutscene.play(this.arrival(), skip: jump);
        this.said += $"play gave {{was_through}}";
    }}
    async func arrival() {{
        await scene.Far.camera.show(fade: 500ms);
        scene.Far.camera.look_at(scene.Wolf);
        let is_there = await scene.Wolf.agent.move_to(vec3(4.0, 0.0, 4.0), within: 0.5);
        this.said += $"the wolf {{is_there}}, ";
    }}
}}"#
    )
}

/// Through which camera the game is shown, and what is seen.
fn shown(game: &Game) -> (String, SeenView3D) {
    let mut cameras = game.world.query::<Camera3D>().filter(|(_, camera)| camera.active);
    let (id, _) = cameras.next().expect("no camera is active");
    assert!(cameras.next().is_none(), "two cameras are active");
    (game.world.entity(id).unwrap().name.to_string(), CameraFade3D::shown(&game.world, id, 1.0).unwrap())
}

/// How far a camera looks past a place, as the cosine of the angle between.
fn aim(game: &Game, camera: &str, at: Vec3) -> f32 {
    let view = SeenView3D::of(&game.world, game.entity(camera), 1.0).unwrap();
    (view.rotation * Vec3::NEG_Z).dot((at - view.position).normalize())
}

/// The ticks of a cutscene that is skipped are those that it has anyway, so a figure ends its way to the bit where it would have.
#[test]
fn a_figure_ends_its_way_when_a_cutscene_is_skipped() {
    let files = Files::scene(&script("if this.tick == 30 { this.begin(); }"), SET);
    let run = |mut game: Game, skips_in: Option<u32>| {
        for tick in 1..=600 {
            let is_pressed = skips_in == Some(tick);
            game.step_with(&TickInput::default().with("jump", 0.0, is_pressed, is_pressed));
        }
        assert_eq!((shown(&game).0.as_str(), game.host.is_skipping(), game.host.take_output().as_str()), ("Near", false, ""));
        (game.at("Wolf").to_array().map(f32::to_bits), game.text("said"))
    };
    let fresh = || boot(&files, "scenes/Main.scene.hor", on_the_vm);
    let whole = run(fresh(), None);
    assert_eq!(whole.1, "the wolf true, play gave true");
    for tick in [31, 45, 100] {
        let skipped = run(fresh(), Some(tick));
        assert_eq!(skipped, (whole.0, "the wolf true, play gave false".into()), "skipped in {tick}");
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    assert_eq!(run(boot_compiled(&files), Some(45)).1, "the wolf true, play gave false");
}

/// Somebody shoots the wolf on its way. The cutscene goes on, and the player gets the camera back.
#[test]
fn a_cutscene_goes_on_when_a_figure_dies_on_its_way() {
    for skips in [false, true] {
        let mut game = Game::new(&script("if this.tick == 30 { this.begin(); } if this.tick == 90 { destroy(scene.Wolf); }"), SET);
        for tick in 1..=120 {
            let is_pressed = skips && tick == 80;
            game.step_with(&TickInput::default().with("jump", 0.0, is_pressed, is_pressed));
            // The wolf leaves at the end of tick 90, and in the next one the scene is through.
            assert_eq!(shown(&game).0 == "Far", (30..=90).contains(&tick), "tick {tick}");
        }
        assert_eq!(game.text("said"), format!("the wolf false, play gave {}", !skips));
        assert_eq!(game.host.take_output(), "");
    }
}

#[test]
fn a_view_goes_softly_from_one_camera_to_another() {
    let body = r#"if this.tick == 5 { scene.Far.camera.show(fade: 1s); }
        if this.tick == 100 { scene.Near.camera.show(); }"#;
    let mut game = Game::new(&script(body), SET);
    let (near, far) = (Vec3::new(0.0, 2.0, 10.0), Vec3::new(10.0, 4.0, 0.0));
    for tick in 1..=110_u32 {
        game.step();
        let share = (tick.saturating_sub(5) as f32 / 60.0).min(1.0);
        let (name, view) = shown(&game);
        let (expected, place, fov) = match tick {
            ..5 => ("Near", near, 60.0),
            5..100 => ("Far", near.lerp(far, share), 60.0 - 30.0 * share),
            _ => ("Near", near, 60.0),
        };
        assert_eq!(name, expected, "tick {tick}");
        assert!((view.position - place).length() < 1e-2, "tick {tick}: {} instead of {place}", view.position);
        assert!((view.camera.fov - fov).abs() < 0.05, "tick {tick}: {} instead of {fov}", view.camera.fov);
    }
    assert!(!game.world.resources.contains::<CameraFade3D>());
}

#[test]
fn a_camera_keeps_looking_at_what_a_script_says() {
    let body = r#"let camera = scene.Far.camera;
        if this.tick == 5 { camera.look_at(vec3(0.0, 0.0, 0.0)); }
        if this.tick == 20 { camera.look_at(scene.Wolf); scene.Wolf.agent.move_to(vec3(4.0, 0.0, 4.0)); }
        if this.tick == 80 { camera.look_at(); }
        if this.tick == 90 { camera.look_at(scene.Wolf); }
        if this.tick == 100 { destroy(scene.Wolf); }"#;
    let mut game = Game::new(&script(body), SET);
    let to = |game: &mut Game, tick: u64| {
        while game.host.tick() < tick {
            game.step();
        }
    };
    to(&mut game, 4);
    assert!(aim(&game, "Far", Vec3::ZERO) < 0.9, "it looks straight ahead");
    to(&mut game, 19);
    assert!(aim(&game, "Far", Vec3::ZERO) > 0.99999);
    for tick in 21..80 {
        to(&mut game, tick);
        let wolf = game.at("Wolf");
        assert!(aim(&game, "Far", wolf) > 0.99999, "tick {tick}: {}", aim(&game, "Far", wolf));
    }
    let turn = |game: &Game| SeenView3D::of(&game.world, game.entity("Far"), 1.0).unwrap().rotation;
    to(&mut game, 80);
    let left = turn(&game);
    to(&mut game, 89);
    assert_eq!(turn(&game), left, "it was let go");
    assert!(aim(&game, "Far", game.at("Wolf")) < 0.9999, "the wolf went on");
    to(&mut game, 99);
    assert!(aim(&game, "Far", game.at("Wolf")) > 0.99999);
    to(&mut game, 102);
    let last = turn(&game);
    to(&mut game, 120);
    assert_eq!(turn(&game), last, "it stays as it was when the wolf went");
    assert_eq!(game.host.take_output(), "");
}

#[test]
fn going_back_leads_into_the_middle_of_a_fade_and_of_a_look() {
    let mut game = Game::new(&script("if this.tick == 30 { this.begin(); }"), SET);
    game.host.record_history(200);
    let step = |game: &mut Game| {
        game.step();
        shown(game)
    };
    let all: Vec<_> = (0..150).map(|_| step(&mut game)).collect();
    for back in [20, 40, 62, 100] {
        game.host.rewind_to_tick(&mut game.world, back as u64).unwrap();
        for (at, expected) in all.iter().enumerate().skip(back) {
            assert_eq!(&step(&mut game), expected, "tick {} after going back to {back}", at + 1);
        }
    }
}

/// The game goes somewhere else in the middle of a cutscene. The next scene begins with the controls in the hands of the
/// player, and the last hooks of the one before can save.
#[test]
fn a_cutscene_ends_with_its_scene() {
    let probe = r#"behaviour Probe {
    var tick: int = 0;
    var said: text = "";
    on ready { this.said += $"{cutscene.playing} {load("gold")} "; }
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 3 { cutscene.play(this.fight(), letterbox: true); this.said += $"{cutscene.playing}"; }
    }
    async func fight() { await scene.Far.camera.show(fade: 1s); await 9s; }
    on destroy { save("gold", 4); }
}"#;
    let main = format!("scene 3d\n{SET}");
    let files = Files::new(&[("scripts/Probe.hor", probe), ("scenes/Main.scene.hor", &main), ("scenes/Cave.scene.hor", &main)]);
    let mut game = boot(&files, "scenes/Main.scene.hor", on_the_vm);
    for _ in 0..20 {
        game.step();
    }
    assert_eq!((game.text("said").as_str(), shown(&game).0.as_str()), ("false null true", "Far"));
    game.go(&files, "scenes/Cave.scene.hor");
    game.step();
    assert_eq!((game.text("said").as_str(), shown(&game).0.as_str()), ("false 4 ", "Near"));
    for _ in 0..20 {
        game.step();
    }
    assert_eq!((game.text("said").as_str(), shown(&game).0.as_str()), ("false 4 true", "Far"), "it can play one of its own");
    assert_eq!(game.host.take_output(), "");
}
