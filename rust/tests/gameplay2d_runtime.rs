//! What scripts of a 2D project do with the sounds and the animated sprites of their scene.
#![cfg(all(feature = "scripting", feature = "audio", feature = "assets"))]

use std::{collections::BTreeMap, io, path::PathBuf, sync::Arc};

use horizon::{
    assets2d::{Assets2D, SceneAssets, SpriteSource},
    audio::{AudioMixer, SceneAudioSource2D},
    components2d::{Animator2D, DebugDraw2D, ParticleEmitter, SpriteRenderer, TileMapComponent},
    camera::Camera2DControllerComponent,
    content::{ContentStore, MemorySource},
    gameplay::{GameplayHost, ProjectFiles, Question, ReplayChange, ScriptProject, ScriptSource, SoundRequest, TickInput},
    glam::Vec2,
    hidl::Value,
    scene::{EntityId, World},
};

#[path = "gameplay2d_runtime/cutscenes.rs"]
mod cutscenes;

const DT: f32 = 1.0 / 64.0;
const PROJECT: &str = "project { name: \"Test\", namespace: Test, version: 0.1.0, typing: loose }";
const RATE: u32 = 48_000;

/// Two clips of two pictures, a quarter of a second each.
const SHEET: &str = r#"let sheet = {
    images: {
        strip: {
            file: "strip.png",
            cell: (4, 4),
            sprites: {
                idle: { cell: (0, 0), step: (4, 0), frames: 2, time: 0.25, repeat: 0 },
                run: { cell: (2, 0), step: (4, 0), frames: 2, time: 0.25, repeat: 0 },
            },
        },
    },
};
"#;

struct Files(BTreeMap<String, Vec<u8>>);

impl ProjectFiles for Files {
    fn list(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.get(path).cloned().ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba([255; 4])).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// One second of a loud square wave.
fn wav() -> Vec<u8> {
    let samples: Vec<u8> =
        (0..RATE).flat_map(|n| if n / 50 % 2 == 0 { 20_000i16 } else { -20_000 }.to_le_bytes()).collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + samples.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16, 1].map(u16::to_le_bytes).concat());
    out.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
    out.extend([2u16, 16].map(u16::to_le_bytes).concat());
    out.extend(b"data");
    out.extend((samples.len() as u32).to_le_bytes());
    out.extend(samples);
    out
}

struct Game {
    host: GameplayHost,
    world: World,
    mixer: Arc<AudioMixer>,
}

impl Game {
    fn new(script: &str, scene: &str) -> Self {
        Self::of(PROJECT, script, scene, None)
    }

    /// `saves` is where the player's things are kept.
    fn of(manifest: &str, script: &str, scene: &str, saves: Option<PathBuf>) -> Self {
        Self::with(manifest, script, scene, saves, Vec::new())
    }

    /// `more` are files beside the usual ones.
    fn with(manifest: &str, script: &str, scene: &str, saves: Option<PathBuf>, more: Vec<(&str, Vec<u8>)>) -> Self {
        let text = |text: &str| text.as_bytes().to_vec();
        let files = [
            ("project.hor", text(manifest)),
            ("scripts/Probe.hor", text(script)),
            ("scenes/Main.scene.hor", text(&format!("scene 2d\n{scene}"))),
            ("assets/strip.sheet.hor", text(SHEET)),
            ("assets/strip.png", png(16, 4)),
            ("assets/flat.png", png(8, 8)),
            ("assets/tone.wav", wav()),
            ("assets/song.wav", wav()),
        ];
        let files: BTreeMap<_, _> = files.into_iter().chain(more).map(|(path, bytes)| (path.to_owned(), bytes)).collect();
        let project = ScriptProject { saves, ..ScriptProject::scan(&Files(files.clone())) };
        let source = MemorySource::from_entries(files).unwrap();
        let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(source))));
        let scope = SceneAssets::new(&assets, "scenes/Main.scene.hor");
        let host = GameplayHost::for_project(project, Some(scope.clone())).unwrap_or_else(|error| panic!("{error}"));
        let mut world = World::new();
        let mixer = Arc::new(AudioMixer::new(RATE));
        world.resources.insert(scope.clone());
        world.resources.insert(mixer.clone());
        let scene = scope.scene_spec("scenes/Main.scene.hor").unwrap();
        let report = scene.apply_with(&mut world, host.registry(), Some(&scope));
        assert!(report.is_clean(), "{report:?}");
        world.initialize_all();
        Self { host, world, mixer }
    }

    /// The game as it is now, to the bit.
    fn state(&self) -> Vec<u8> {
        self.host.state_digest(&self.world).unwrap()
    }

    /// A tick as the player runs it.
    fn step(&mut self) {
        self.host.step(&mut self.world, DT, &TickInput::default()).unwrap_or_else(|error| panic!("{error}"));
        self.host.play_sounds(&mut self.world);
        self.world.update(DT);
    }

    /// The same, and how the tick ended before the next picture.
    fn step_told(&mut self) -> Vec<u8> {
        self.host.step(&mut self.world, DT, &TickInput::default()).unwrap_or_else(|error| panic!("{error}"));
        let state = self.state();
        self.host.play_sounds(&mut self.world);
        self.world.update(DT);
        state
    }

    fn steps(&mut self, count: usize) {
        (0..count).for_each(|_| self.step());
    }

    fn entity(&self, name: &str) -> EntityId {
        self.world.find(name).unwrap()
    }

    fn text(&self, field: &str) -> String {
        match self.host.script_field(self.entity("Probe"), "probe", field) {
            Some(Value::String(text)) => text,
            other => panic!("{field} is {other:?}"),
        }
    }

    fn is_playing(&self, name: &str) -> bool {
        self.world.get::<SceneAudioSource2D>(self.entity(name)).unwrap().is_playing()
    }

    fn loudest(&self) -> f32 {
        self.mixer.render_frames(4_800).iter().fold(0.0, |loudest, sample| sample.abs().max(loudest))
    }

    /// Where the picture that is shown lies in the strip, in pictures.
    fn picture(&self, name: &str) -> f32 {
        let frame = self.world.get::<SpriteRenderer>(self.entity(name)).unwrap().frame.as_ref().unwrap();
        assert_eq!(frame.frame_size, Vec2::splat(4.0));
        frame.source.x / 4.0
    }

    fn animator(&self, name: &str) -> &Animator2D {
        self.world.get::<Animator2D>(self.entity(name)).unwrap()
    }
}

#[test]
fn a_script_starts_and_stops_a_sound() {
    let mut game = Game::new(
        "behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 { scene.Horn.sound.play(); }
        if this.tick == 4 { scene.Horn.sound.stop(); }
    }
}",
        r#"entity Probe { Probe probe {} }
        entity Horn { AudioSource2D sound { audio: "assets/tone.wav", spatialize: false } }"#,
    );
    game.step();
    assert!(!game.is_playing("Horn"));
    assert_eq!(game.loudest(), 0.0);
    game.step();
    assert!(game.is_playing("Horn"));
    assert!(game.loudest() > 0.1);
    game.steps(2);
    assert!(!game.is_playing("Horn"));
    game.loudest();
    assert_eq!(game.loudest(), 0.0);
}

#[test]
fn a_sound_can_start_with_its_scene() {
    let game = |autoplay| {
        let scene = format!(
            r#"entity Probe {{ Probe probe {{}} }}
            entity Wind {{ AudioSource2D sound {{ audio: "assets/tone.wav", loop: true, spatialize: false, autoplay: {autoplay} }} }}"#
        );
        let mut game = Game::new("behaviour Probe {}", &scene);
        game.step();
        game.loudest()
    };
    assert!(game(true) > 0.1);
    assert_eq!(game(false), 0.0);
}

#[test]
fn going_back_keeps_the_sounds_of_the_scene() {
    let mut game = Game::new(
        "behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) { this.tick += 1; if this.tick == 20 { scene.Horn.sound.play(); } }
}",
        r#"entity Probe { Probe probe {} }
        entity Wind { AudioSource2D sound { audio: "assets/tone.wav", loop: true, spatialize: false, autoplay: true } }
        entity Horn { AudioSource2D sound { audio: "assets/tone.wav", spatialize: false } }"#,
    );
    game.host.record_history(60);
    game.steps(30);
    assert_eq!(game.mixer.playing(), 2);
    game.host.rewind_to_tick(&mut game.world, 10).unwrap();
    game.step();
    assert!(game.is_playing("Wind"));
    assert!(!game.is_playing("Horn"));
    game.loudest();
    assert_eq!(game.mixer.playing(), 1, "no voice is left from the time that is undone");
    game.steps(9);
    assert!(game.is_playing("Horn"));
}

const SPRITE: &str = r#"entity Probe { Probe probe {} }
    entity Hero {
        Sprite2D sprite { asset: "assets/strip.sheet.hor", sprite_name: "idle" },
        Animator2D animator {},
    }"#;

#[test]
fn a_sprite_plays_the_animation_of_its_sheet() {
    let mut game = Game::new("behaviour Probe {}", SPRITE);
    let mut seen = Vec::new();
    for _ in 0..40 {
        game.step();
        let picture = game.picture("Hero");
        if seen.last() != Some(&picture) {
            seen.push(picture);
        }
    }
    assert_eq!(seen, [0.0, 1.0, 0.0]);
}

#[test]
fn a_script_can_say_what_is_played_in_each_tick() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var seen: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        let animator = scene.Hero.animator;
        if this.tick < 40 { animator.play("run"); }
        if this.tick == 10 { this.seen = $"{animator.clip} {animator.playing}"; }
        if this.tick == 40 { animator.time = 0; }
        if this.tick == 50 { animator.stop(); }
        if this.tick == 60 { animator.play("idle"); animator.speed = 2.0; }
    }
}"#,
        SPRITE,
    );
    game.steps(10);
    assert_eq!(game.text("seen"), "run true");
    assert_eq!((game.picture("Hero"), game.animator("Hero").time()), (2.0, 10.0 * DT));
    game.steps(10);
    assert_eq!(game.picture("Hero"), 3.0, "it goes on although it is asked for in each tick");
    game.steps(20);
    assert_eq!((game.picture("Hero"), game.animator("Hero").time()), (2.0, DT), "it began again");
    game.steps(15);
    assert!(!game.animator("Hero").playing);
    assert_eq!(game.animator("Hero").time(), 10.0 * DT);
    game.steps(5);
    let animator = game.animator("Hero");
    assert_eq!((animator.clip.as_str(), animator.speed, animator.time()), ("idle", 2.0, 2.0 * DT));
    assert_eq!(game.picture("Hero"), 0.0);
}

#[test]
fn the_end_of_a_clip_is_told_once_and_again_after_going_back() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    on ready { nodes.Body.animator.loop = false; nodes.Body.animator.play("run"); }
    on fixed_tick(dt) { this.tick += 1; }
    func on_finished(clip: text) {
        this.log += $"{clip}@{this.tick} ";
        if clip == "run" { nodes.Body.animator.play("idle"); }
    }
}"#,
        r#"entity Probe {
            Probe probe {},
            entity Body { Sprite2D sprite { asset: "assets/strip.sheet.hor" }, Animator2D animator {} },
        }"#,
    );
    game.host.record_history(200);
    game.steps(100);
    let log = game.text("log");
    assert_eq!((log.matches("run@").count(), log.matches("idle@").count()), (1, 1), "{log}");
    game.host.rewind_to_tick(&mut game.world, 20).unwrap();
    assert_eq!(game.text("log"), "");
    game.steps(80);
    assert_eq!(game.text("log"), log);
    // The end is told in the tick after it, so going back to right there must neither lose it nor tell it twice.
    let ends: Vec<u64> = log.split_whitespace().map(|told| told.split_once('@').unwrap().1.parse().unwrap()).collect();
    for back in ends.iter().flat_map(|end| end - 2..=end + 2).filter(|&back| back < 100) {
        game.host.rewind_to_tick(&mut game.world, back).unwrap();
        game.steps((100 - back) as usize);
        assert_eq!(game.text("log"), log, "from tick {back}");
    }
}

#[test]
fn a_clip_stays_at_its_end_until_a_script_sets_the_time() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var ends: int = 0;
    on ready { me.animator.loop = false; }
    on fixed_tick(dt) {
        this.tick += 1;
        me.animator.play("run");
        if this.tick == 200 { me.animator.time = 0; }
    }
    func on_finished(clip: text) { this.ends += 1; }
}"#,
        r#"entity Probe { Probe probe {}, Sprite2D sprite { asset: "assets/strip.sheet.hor" }, Animator2D animator {} }"#,
    );
    game.steps(190);
    let last = (game.picture("Probe"), game.animator("Probe").time());
    assert_eq!(number(&game, "ends"), 1.0);
    game.steps(9);
    assert_eq!((game.picture("Probe"), game.animator("Probe").time()), last);
    game.step();
    assert_eq!(game.animator("Probe").time(), DT);
    game.steps(190);
    assert_eq!(number(&game, "ends"), 2.0);
}

/// Words such as `play` and `show` are in the engine too, and nothing in a script says what a neighbour is.
#[test]
fn a_behaviour_names_its_functions_as_the_engine_does() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var said: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 {
            me.door.play();
            me.door.show("a");
            me.door.show("b", loud: true);
            me.door.show("c", times: 3);
            scene.Probe.door.show(times: 2, name: "d");
            me.animator.play(clip: "run");
            me.Eye.view.show(fade: 250ms);
            this.said = me.door.said;
        }
    }
}
behaviour Door {
    var said: text = "";
    func play() { this.said += "played "; }
    func show(name: text, loud: bool = false, times: int = 1) { this.said += $"{name} {loud} {times} "; }
}"#,
        r#"entity Probe {
    Probe probe {}, Door door {}, Sprite2D sprite { asset: "assets/strip.sheet.hor" }, Animator2D animator {},
    entity Eye { Camera2D view { viewport: (320, 180), active: false } },
}"#,
    );
    game.steps(40);
    assert_eq!(game.text("said"), "played a false 1 b true 1 c false 3 d false 2 ");
    let shown = horizon::camera::ActiveCamera2D::shown(&game.world).unwrap().source.owner;
    assert_eq!(&*game.world.entity(shown).unwrap().name, "Eye");
    assert_eq!(game.host.take_output(), "");
}

#[test]
fn a_script_gives_a_sprite_a_sheet() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 { scene.Hero.sprite.asset = "assets/strip.sheet.hor"; scene.Hero.animator.play("run"); }
    }
}"#,
        r#"entity Probe { Probe probe {} }
        entity Hero { Sprite2D sprite { asset: "assets/flat.png" }, Animator2D animator {} }"#,
    );
    game.steps(3);
    assert_eq!(game.world.get::<SpriteSource>(game.entity("Hero")).unwrap().asset_path, "assets/strip.sheet.hor");
    assert_eq!(game.picture("Hero"), 2.0);
    game.steps(16);
    assert_eq!(game.picture("Hero"), 3.0);
}

/// An Aseprite file of 4 by 4 pixels with a picture for each of `times`, which are milliseconds, and `tags` of a name with
/// its first and last picture.
fn aseprite(times: &[u16], tags: &[(&str, u16, u16)]) -> Vec<u8> {
    let words = |words: &[u16]| words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>();
    let long = |number: usize| (number as u32).to_le_bytes();
    let text = |text: &str| [&words(&[text.len() as u16])[..], text.as_bytes()].concat();
    let chunk = |kind: u16, body: &[u8]| [&long(body.len() + 6)[..], &words(&[kind]), body].concat();
    // It is visible and has pixels.
    let layer = chunk(0x2004, &[words(&[1, 0, 0, 0, 0, 0]), vec![255, 0, 0, 0], text("all")].concat());
    let tags = tags.iter().map(|(name, first, last)| {
        [words(&[*first, *last]), vec![0], words(&[0]), vec![0; 10], text(name)].concat()
    });
    let tags = [words(&[tags.len() as u16]), vec![0; 8], tags.collect::<Vec<_>>().concat()].concat();
    let mut once = vec![layer, chunk(0x2018, &tags)];
    let frames = times.iter().map(|time| {
        // Pixels as they are, at the corner of the first layer.
        let cel = [words(&[0, 0, 0]), vec![255], words(&[0]), vec![0; 7], words(&[4, 4]), vec![255; 4 * 4 * 4]].concat();
        once.push(chunk(0x2005, &cel));
        let chunks = std::mem::take(&mut once);
        let body = chunks.concat();
        let count = chunks.len();
        [&long(body.len() + 16)[..], &words(&[0xF1FA, count as u16, *time, 0]), &long(count), &body].concat()
    });
    let frames = frames.collect::<Vec<_>>().concat();
    let mut out = [&long(frames.len() + 128)[..], &words(&[0xA5E0, times.len() as u16, 4, 4, 32]), &long(1)].concat();
    out.resize(128, 0);
    [out, frames].concat()
}

#[test]
fn a_script_plays_what_an_aseprite_file_names() {
    let mut game = Game::with(
        PROJECT,
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 { me.animator.play("run"); }
        if this.tick == 40 { me.animator.play("idle"); }
    }
}"#,
        r#"entity Probe { Probe probe {}, Sprite2D sprite { asset: "assets/hero.aseprite" }, Animator2D animator {} }"#,
        None,
        vec![("assets/hero.aseprite", aseprite(&[125, 125, 250, 250], &[("idle", 0, 1), ("run", 2, 3)]))],
    );
    game.steps(3);
    assert_eq!(game.picture("Probe"), 2.0);
    game.steps(16);
    assert_eq!(game.picture("Probe"), 3.0);
    game.steps(16);
    assert_eq!(game.picture("Probe"), 2.0, "it begins anew");
    game.steps(6);
    assert_eq!(game.picture("Probe"), 0.0);
    // Each picture has its own time in the file.
    game.steps(8);
    assert_eq!(game.picture("Probe"), 1.0);
}

#[test]
fn a_sound_outlives_the_entity_that_asked_for_it() {
    let mut game = Game::new(
        r#"behaviour Probe {
    on fixed_tick(dt) {
        play_sound("assets/tone.wav", at: me.position, volume: 0.5);
        destroy(me);
    }
}"#,
        "entity Probe { position: (10, 0), Probe probe {} }",
    );
    game.host.record_history(60);
    game.step();
    assert!(game.world.find("Probe").is_none());
    game.steps(3);
    assert_eq!(game.mixer.playing(), 1, "it is played once");
    let loud = game.loudest();
    assert!(loud > 0.1 && loud < 0.4, "{loud}");
}

/// A floor from -100 to 100 whose upper edge is at 0, a wall whose left edge is at 40, and the one who asks.
const ROOM: &str = r#"entity Probe { position: (0, 10), Collider2D hull { size: (8, 8) }, Probe probe {} }
    entity Floor { position: (0, -10), Collider2D box { size: (200, 20) } }
    entity Wall { position: (50, 20), Collider2D box { size: (20, 40) } }"#;

#[test]
fn a_script_looks_with_rays_and_circles() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var seen: text = "";
    var near: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick != 3 { return; }
        let wall = physics2d.raycast(me.position, vec2(1.0, 0.0), 100.0);
        let none = physics2d.raycast(me.position, vec2(1.0, 0.0), 30.0);
        this.seen = $"{wall.entity.name} {wall.distance} {wall.normal.x} {none == null}";
        for thing in physics2d.overlap(me.position, 45.0) { this.near += thing.name + " "; }
    }
}"#,
        ROOM,
    );
    game.steps(3);
    assert_eq!(game.text("seen"), "Wall 40 -1 true");
    assert_eq!(game.text("near"), "Floor Wall ", "without the one who asks");
}

/// The checker refuses it for a `Hit2D`, and what is `dynamic` can be one.
#[test]
fn a_tween_of_what_can_not_change_is_said_and_the_game_goes_on() {
    let mut game = Game::new(
        r#"struct Spot { height: float }
behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick != 3 { return; }
        this.shorten(physics2d.raycast(me.position, vec2(1.0, 0.0), 100.0));
        this.sink(Spot { height: 1.0 });
    }
    // What the compiler can follow it refuses itself.
    func shorten(hit: dynamic) { tween(hit.distance, to: 0.0, time: 1s); }
    func sink(spot: dynamic) { tween(spot.height, to: 0.0, time: 1s); }
}"#,
        ROOM,
    );
    game.steps(10);
    assert_eq!(number(&game, "tick"), 10.0);
    let said = game.host.take_output();
    assert!(said.contains("tween of `distance`: 'distance' is read-only."), "{said}");
    assert!(said.contains("tween of `height`: fields of a struct can't be changed"), "{said}");
}

/// What a script writes into a component is another kind of value until the component has made its own of it.
#[test]
fn a_tween_begins_with_what_the_script_set_just_before() {
    let game = |when: &str| {
        let script = r#"behaviour Probe {
    var since: int = 0;
    WHEN
    func begin() {
        if this.since > 0 { return; }
        this.since = 1;
        me.sprite.tint = 0xff0000;
        me.sprite.roughness = 0.0;
        me.rotation = 0deg;
        tween(me.sprite.tint, to: 0x00ff00, time: 1s);
        tween(me.sprite.roughness, to: 1.0, time: 1s);
        tween(me.rotation, to: 90deg, time: 1s);
    }
    on fixed_tick(dt) { if this.since > 0 { this.since += 1; } }
}"#;
        let scene = r#"entity Probe {
            Probe probe {},
            Sprite2D sprite { asset: "assets/strip.sheet.hor" },
            Animator2D animator { loop: false },
            Hurtbox2D body { size: (20, 20), layer: 2, mask: 1 },
        }
        entity Claw { Hitbox2D claw { size: (20, 20), layer: 1, mask: 2 } }"#;
        Game::new(&script.replace("WHEN", when), scene)
    };
    for when in [
        "on ready { this.begin(); }",
        "func on_hit(hit) { this.begin(); }",
        "func on_finished(clip: text) { this.begin(); }",
        "on tick(dt) { this.begin(); }",
    ] {
        let mut game = game(when);
        let mut ticks = 0;
        // The script is there from the first tick on.
        game.step();
        while number(&game, "since") < 33.0 {
            game.step();
            ticks += 1;
            assert!(ticks < 200, "`{when}` was never called");
        }
        let sprite = |game: &Game| {
            let sprite = game.world.get::<SpriteRenderer>(game.entity("Probe")).unwrap();
            (sprite.tint, sprite.roughness)
        };
        let turn = |game: &Game| game.world.transform(game.entity("Probe")).unwrap().rotation;
        let (tint, roughness) = sprite(&game);
        assert!((0.3..0.7).contains(&tint.r) && (0.3..0.7).contains(&tint.g), "`{when}`: {tint:?}");
        assert!((0.3..0.7).contains(&roughness), "`{when}`: {roughness}");
        assert!((27.0..63.0).contains(&turn(&game)), "`{when}`: {}", turn(&game));
        game.steps(40);
        let (tint, roughness) = sprite(&game);
        assert_eq!((tint.r, tint.g, roughness), (0.0, 1.0, 1.0), "`{when}`");
        assert!((turn(&game) - 90.0).abs() < 1e-3, "`{when}`: {}", turn(&game));
    }
}

#[test]
fn a_tween_ends_when_something_else_takes_its_field_over() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var way: dynamic = 0.0;
    var said: text = "";
    on ready { this.tint(); this.own(); }
    func tint() {
        me.sprite.tint = 0xff0000;
        let got_there = await tween(me.sprite.tint, to: 0x00ff00, time: 10s);
        this.said += $"tint {got_there} at {this.tick} ";
    }
    func own() {
        let got_there = await tween(this.way, to: 100.0, time: 10s);
        this.said += $"way {got_there} at {this.tick} ";
    }
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 5 { me.sprite.tint = 0xff0000; tween(me.sprite.tint, to: 0x0000ff, time: 100ms); }
        if this.tick == 20 { this.way = "taken"; }
    }
}"#,
        r#"entity Probe { Probe probe {}, Sprite2D sprite { asset: "assets/flat.png" } }"#,
    );
    game.steps(30);
    let said = game.text("said");
    assert!(said.contains("tint false at 5 ") && said.contains("way false at 20 "), "{said}");
    assert_eq!(game.text("way"), "taken");
    let tint = game.world.get::<SpriteRenderer>(game.entity("Probe")).unwrap().tint;
    assert_eq!((tint.r, tint.g, tint.b), (0.0, 0.0, 1.0));
}

#[test]
fn a_script_finds_the_place_under_the_pointer() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var seen: text = "";
    on fixed_tick(dt) {
        let view = scene.Camera.view;
        let goal = view.screen_to_world(input.pointer());
        let back = view.world_to_screen(goal);
        this.seen = $"{round(goal.x)} {round(goal.y)} {round(back.x * 10.0)} {round(back.y * 10.0)}";
    }
}"#,
        r#"entity Probe { Probe probe {} }
        entity Camera { position: (100, 50), Camera2D view { viewport: (320, 180), zoom: 1 } }"#,
    );
    let input = TickInput::default().with("pointer_x", 1.0, false, false).with("pointer_y", -0.5, false, false);
    game.host.step(&mut game.world, DT, &input).unwrap();
    assert_eq!(game.text("seen"), "190 5 10 -5");
}

#[test]
fn a_script_shakes_bursts_and_pushes_and_again_after_going_back() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick != 5 { return; }
        scene.Camera.view.shake(6.0, 300ms);
        scene.Sparks.sparks.burst(20);
        scene.Sparks.sparks.burst(5);
        scene.Crate.body.apply_impulse(vec2(30.0, 0.0));
    }
}"#,
        r#"entity Probe { Probe probe {} }
        entity Camera { Camera2D view { viewport: (320, 180), zoom: 1 } }
        entity Sparks { ParticleEmitter2D sparks { emitting: false, rate: 0 } }
        entity Crate { RigidBody2D body { mass: 2, gravity_scale: 0, box_size: (8, 8) } }"#,
    );
    game.host.record_history(60);
    game.steps(4);
    assert_eq!(game.world.transform(game.entity("Crate")).unwrap().position, Vec2::ZERO);
    game.steps(4);
    let state = |game: &Game| {
        let sparks = game.world.get::<ParticleEmitter>(game.entity("Sparks")).unwrap().count();
        let camera = game.world.get::<Camera2DControllerComponent>(game.entity("Camera")).unwrap();
        (sparks, camera.camera.position != Vec2::ZERO, game.world.transform(game.entity("Crate")).unwrap().position)
    };
    let seen = state(&game);
    assert_eq!((seen.0, seen.1), (25, true));
    assert!(seen.2.x > 0.5 && seen.2.y == 0.0, "{}", seen.2);
    game.host.rewind_to_tick(&mut game.world, 3).unwrap();
    assert_eq!(state(&game).0, 0);
    game.steps(5);
    assert_eq!(state(&game).0, 25);
    assert_eq!(state(&game).2, seen.2);
}

/// `on ready` runs at the end of the tick that spawns an entity, before it has a body.
#[test]
fn a_spawned_body_takes_what_on_ready_gives_it() {
    let prefab = |entity: &str| format!("prefab 2d\nentity {entity}").into_bytes();
    let mut game = Game::with(
        PROJECT,
        "behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) { this.tick += 1; if this.tick == 2 { spawn(prefabs.stone, at: vec2(0, 0)); spawn(prefabs.walker, at: vec2(0, 100)); } }
}
behaviour Kicked { on ready { me.body.apply_impulse(vec2(60.0, 0.0)); } }
behaviour Walks { on ready { me.body.velocity = vec2(30.0, 0.0); } }",
        "entity Probe { Probe probe {} }",
        None,
        vec![
            ("prefabs/stone.prefab.hor", prefab("Stone { Kicked kicked {}, RigidBody2D body { mass: 2, gravity_scale: 0, box_size: (8, 8) } }")),
            ("prefabs/walker.prefab.hor", prefab("Walker { Walks walks {}, CharacterBody2D body {} }")),
        ],
    );
    game.steps(62);
    for name in ["Stone", "Walker"] {
        let x = game.world.transform(game.entity(name)).unwrap().position.x;
        assert!((25.0..32.0).contains(&x), "{name} has gone {x} in a second");
    }
}

#[test]
fn an_emitter_throws_what_its_scene_says_once() {
    let mut game = Game::new(
        "behaviour Probe { var tick: int = 0; on fixed_tick(dt) { this.tick += 1; if this.tick == 5 { me.sparks.burst(4); } } }",
        "entity Probe { Probe probe {}, ParticleEmitter2D sparks { emitting: false, burst_at_start: 30, lifetime: 9 } }",
    );
    let count = |game: &Game| game.world.get::<ParticleEmitter>(game.entity("Probe")).unwrap().count();
    game.host.record_history(60);
    game.step();
    assert_eq!(count(&game), 30);
    game.steps(3);
    assert_eq!(count(&game), 30);
    game.steps(6);
    assert_eq!(count(&game), 34);
    game.host.rewind_to_tick(&mut game.world, 2).unwrap();
    assert_eq!(count(&game), 30);
    game.step();
    assert_eq!(count(&game), 30, "it began long ago");
}

fn number(game: &Game, field: &str) -> f64 {
    let value = game.host.script_field(game.entity("Probe"), "probe", field);
    value.as_ref().and_then(Value::as_f64).unwrap_or_else(|| panic!("{field} is {value:?}"))
}

#[test]
fn a_field_moves_softly_to_another_value() {
    // The share of the way after half of the time.
    for (ease, half) in [("linear", 0.5), ("in_quad", 0.25), ("out_quad", 0.75)] {
        let script = format!(
            r#"behaviour Probe {{
    var height: f32 = 0.0;
    var done: int = 0;
    var tick: int = 0;
    on fixed_tick(dt) {{ this.tick += 1; if this.tick == 1 {{ this.rise(); }} }}
    func rise() {{
        await tween(this.height, to: 100.0, time: 500ms, ease: {ease});
        this.done = this.tick;
    }}
}}"#
        );
        for rate in [32.0, 64.0] {
            let mut game = Game::new(&script, "entity Probe { Probe probe {} }");
            let half_way = (rate / 4.0) as usize;
            let steps = |game: &mut Game, count: usize| {
                for _ in 0..count {
                    game.host.step(&mut game.world, 1.0 / rate as f32, &TickInput::default()).unwrap();
                }
            };
            steps(&mut game, 1);
            assert_eq!(number(&game, "height"), 0.0);
            steps(&mut game, half_way);
            assert!((number(&game, "height") - 100.0 * half).abs() < 1e-3, "{ease} at {rate}: {}", number(&game, "height"));
            steps(&mut game, half_way - 1);
            assert!(number(&game, "height") < 100.0 && number(&game, "done") == 0.0);
            steps(&mut game, 2);
            assert_eq!(number(&game, "height"), 100.0, "{ease} at {rate}");
            assert!(number(&game, "done") > 0.0);
        }
    }
}

#[test]
fn going_back_leads_into_the_middle_of_a_tween() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 1 { tween(scene.Gate.position, to: vec2(0.0, 64.0), time: 1s); }
        if this.tick == 40 { tween(scene.Gate.position, to: vec2(0.0, 0.0), time: 500ms); }
        if this.tick == 60 { destroy(scene.Gate); }
    }
}"#,
        "entity Probe { Probe probe {} } entity Gate { Sprite2D sprite {} }",
    );
    game.host.record_history(100);
    let height = |game: &Game| game.world.transform(game.entity("Gate")).unwrap().position.y;
    game.steps(20);
    let early = height(&game);
    assert!((early - 19.0).abs() < 1.01, "{early}");
    game.steps(20);
    let turned = height(&game);
    game.steps(10);
    let late = height(&game);
    assert!(late < turned, "the second one took over, {late} after {turned}");
    // It ends with its entity.
    game.steps(40);
    assert!(game.world.find("Gate").is_none());
    game.host.rewind_to_tick(&mut game.world, 20).unwrap();
    assert_eq!(height(&game), early);
    game.steps(30);
    assert_eq!(height(&game), late);
}

#[test]
fn a_tween_is_a_task() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var left: f32 = 0.0;
    var right: f32 = 0.0;
    var far: f32 = 0.0;
    var said: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 5 { tween(this.far, to: 0.0, time: 1s); }
        if this.tick == 8 { destroy(scene.Gate); }
        // Whoever calls a function that waits, waits with it. So each has a tick of its own, which has nothing left to do then.
        if this.tick == 1 { this.both(); }
        if this.tick == 2 { this.first(); }
        if this.tick == 3 { this.gate(); }
    }
    func say(what: text) { this.said += $"{what}{this.tick} "; }
    func both() {
        await all(tween(this.left, to: 1.0, time: 100ms), tween(this.right, to: 2.0, time: 200ms));
        this.say($"both {this.left} {this.right} at ");
    }
    func first() {
        let way = tween(this.far, to: 100.0, time: 10s);
        this.say("on ");
        let got_there = await way;
        this.say($"replaced {got_there} at ");
    }
    func gate() {
        let got_there = await tween(scene.Gate.position, to: vec2(0.0, 64.0), time: 10s);
        this.say($"gone {got_there} at ");
    }
}"#,
        "entity Probe { Probe probe {} } entity Gate { Sprite2D sprite {} }",
    );
    game.host.record_history(60);
    game.steps(20);
    let said = game.text("said");
    // What waited goes on before the scripts count the tick.
    assert!(said.starts_with("on 2 replaced false at 5 "), "{said}");
    assert!(said.contains("gone false at 8 ") && said.contains("both 1 2 at "), "{said}");
    game.host.rewind_to_tick(&mut game.world, 3).unwrap();
    game.steps(17);
    assert_eq!(game.text("said"), said);
}

/// Whoever waits with a limit goes on when it is over, and the field stays where it got to.
#[test]
fn a_tween_that_takes_too_long_is_given_up() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var slow: f32 = 0.0;
    var quick: f32 = 0.0;
    var said: text = "";
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 1 { this.wait_for_slow(); }
        if this.tick == 2 { this.wait_for_quick(); }
    }
    func wait_for_slow() {
        let got_there = try await tween(this.slow, to: 640.0, time: 10s) within 10fr else false;
        this.said += $"slow {got_there} ";
    }
    func wait_for_quick() {
        let got_there = try await tween(this.quick, to: 1.0, time: 100ms) within 1s else false;
        this.said += $"quick {got_there} ";
    }
}"#,
        "entity Probe { Probe probe {} }",
    );
    game.host.record_history(60);
    game.steps(20);
    assert_eq!(game.text("said"), "quick true slow false ");
    let reached = number(&game, "slow");
    // A tick moves it by one.
    assert!((8.0..=12.0).contains(&reached), "{reached}");
    game.steps(10);
    assert_eq!(number(&game, "slow"), reached);
    game.host.rewind_to_tick(&mut game.world, 5).unwrap();
    game.steps(25);
    assert_eq!(game.text("said"), "quick true slow false ");
    assert_eq!(number(&game, "slow"), reached);
}

/// A tween that a paused task began stands still with it, and has as much time left afterwards as it had. One that belongs to
/// nothing paused goes on, and one that is paused itself waits too.
#[test]
fn a_paused_task_holds_its_tweens() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var led: f32 = 0.0;
    var own: f32 = 0.0;
    var free: f32 = 0.0;
    var said: text = "";
    var lead: Task? = null;
    var alone: Task<bool>? = null;
    on fixed_tick(dt) {
        this.tick += 1;
        if (this.tick == 1) {
            this.lead = this.leads();
            this.alone = tween(this.own, to: 20.0, time: 312.5ms);
            tween(this.free, to: 64.0, time: 1s);
        }
        if (this.tick == 6) { hold(this.lead, true); hold(this.alone, true); }
        if (this.tick == 16) { hold(this.lead, false); }
        if (this.tick == 18) { this.alone?.stop(); }
    }
    async func leads() {
        this.said += "on ";
        let got_there = await tween(this.led, to: 10.0, time: 156.25ms);
        this.said += $"led {got_there} {this.tick} ";
    }
}
func hold(task: Task?, paused: bool) { if (task != null) { task.paused = paused; } }"#,
        "entity Probe { Probe probe {} }",
    );
    game.host.record_history(60);
    let run = |game: &mut Game, ticks: u32| -> Vec<[f64; 3]> {
        let mut fields = vec![];
        for _ in 0..ticks {
            game.step();
            fields.push(["led", "own", "free"].map(|name| number(game, name)));
        }
        fields
    };
    let fields = run(&mut game, 30);
    let all = |at: usize| -> Vec<f64> { fields.iter().map(|now| now[at]).collect() };
    let to = |from: i32, end: i32| (from..=end).map(f64::from);
    let led: Vec<f64> = to(0, 5).chain([5.0; 10]).chain(to(6, 10)).chain([10.0; 9]).collect();
    let own: Vec<f64> = to(0, 5).chain([5.0; 24]).collect();
    assert_eq!((all(0), all(1), all(2)), (led, own, to(0, 29).collect()));
    assert_eq!(game.text("said"), "on led true 20 ");
    for back in [3, 8, 17] {
        game.host.rewind_to_tick(&mut game.world, back).unwrap();
        assert_eq!(run(&mut game, 30 - back as u32), fields[back as usize..], "from tick {back}");
        assert_eq!(game.text("said"), "on led true 20 ");
    }
}

/// An `async func` belongs to whose script made the call. It goes on although the entity whose function it is has gone, and ends
/// with its own.
#[test]
fn a_started_call_ends_with_who_made_it() {
    let mut game = Game::new(
        r#"var log: text = "";
func note(what: text) { log += $"{what} "; }
behaviour Door { public:
    async func opens(who: text): int { for (i in 1..5) { await 2fr; note($"{who}{i}"); } 7 }
}
behaviour First {
    var tick: int = 0;
    on ready { scene.Door.door.opens("a"); note("ready"); }
    on fixed_tick(dt) { this.tick += 1; if (this.tick == 5) { destroy(me); } }
}
behaviour Second {
    var tick: int = 0;
    on ready { let got = await scene.Door.door.opens("b"); note($"got {got}"); }
    on fixed_tick(dt) { this.tick += 1; if (this.tick == 3) { destroy(scene.Door); } }
}
behaviour Probe { var said: text = ""; on fixed_tick(dt) { this.said = log; } }"#,
        "entity Door { Door door {} } entity One { First first {} } entity Two { Second second {} } entity Probe { Probe probe {} }",
    );
    game.steps(16);
    assert_eq!(game.text("said"), "ready a1 b1 a2 b2 b3 b4 got 7 ");
    assert_eq!(game.host.take_output(), "");
}

/// A mistake in a task that nobody waits for ends that alone, and the output says so once.
#[test]
fn a_mistake_in_a_started_call_is_told_of_and_the_game_goes_on() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    var said: text = "";
    on ready { this.fails(); this.said += "ready "; let task = this.fails(); this.said += try $"{await task}" catch (error) error.message; }
    on fixed_tick(dt) { this.tick += 1; }
    async func fails(): int { await 2fr; let none: list<int> = []; none[3] }
}"#,
        "entity Probe { Probe probe {} }",
    );
    game.steps(80);
    assert_eq!(number(&game, "tick"), 80.0);
    assert!(game.text("said").starts_with("ready ") && game.text("said").contains('3'), "{}", game.text("said"));
    let said = game.host.take_output();
    assert_eq!(said.matches("Task 'Probe.fails' failed at scripts/Probe.hor:6").count(), 1, "{said}");
}

/// A script hears of what a tween and an editor set as it does of its own assignments, in front of the rest of the tick.
#[test]
fn a_hook_is_called_for_what_a_tween_and_an_editor_set() {
    let mut game = Game::new(
        r#"class Lamp { public:
    var light: int = 0;
    var said: text = "";
    on change light(old) { this.said += $"{old}>{this.light} "; }
}
behaviour Probe {
    let lamp = Lamp();
    var tick: int = 0;
    var way: float = 0.0;
    var size: int = 1;
    var plain: int = 1;
    var said: text = "";
    var of_lamp: text = "";
    on change way(old) { this.said += $"{old}>{this.way} "; }
    on change size(old) { this.said += $"size {old}>{this.size} "; }
    on ready { tween(this.way, to: 4.0, time: 62.5ms); tween(this.lamp.light, to: 2, time: 62.5ms); }
    on fixed_tick(dt) { this.tick += 1; this.said += $"t{this.tick} "; this.of_lamp = this.lamp.said; }
}"#,
        "entity Probe { Probe probe {} }",
    );
    game.host.record_history(100);
    game.steps(6);
    let moved = game.text("said");
    let ticks: Vec<&str> = moved.split(' ').filter(|word| word.starts_with('t')).collect();
    assert_eq!(ticks, ["t1", "t2", "t3", "t4", "t5", "t6"]);
    let changes: Vec<&str> = moved.split(' ').filter(|word| word.contains('>')).collect();
    assert_eq!(changes, ["0>1", "1>2", "2>3", "3>4"], "{moved}");
    // A whole number that stays the same in a tick is no other one.
    let lamp: Vec<String> = game.text("of_lamp").split_whitespace().map(str::to_owned).collect();
    assert_eq!((lamp.first().map(|one| &one[..2]), lamp.last().map(|one| &one[1..])), (Some("0>"), Some(">2")), "{lamp:?}");
    assert!(lamp.iter().all(|one| one[..1] != one[2..]), "{lamp:?}");

    let probe = game.entity("Probe");
    let set = |game: &mut Game, field: &str, to: f64| {
        game.host.set_script_field(probe, "probe", field, &Value::Number(to)).unwrap();
    };
    set(&mut game, "size", 5.0);
    set(&mut game, "size", 3.0);
    set(&mut game, "plain", 3.0);
    assert_eq!(game.text("said"), moved, "it runs with the scripts of the next tick");
    game.step();
    let once = format!("{moved}size 1>3 t7 ");
    assert_eq!(game.text("said"), once);
    // Whoever puts the old value back has changed nothing.
    set(&mut game, "size", 8.0);
    set(&mut game, "size", 3.0);
    game.step();
    assert_eq!(game.text("said"), format!("{once}t8 "));
    // What waits for the next tick belongs to the history as well.
    game.host.rewind_to_tick(&mut game.world, 6).unwrap();
    game.step();
    assert_eq!(game.text("said"), once);
}

/// The saved script has another kind of value there, which the tween knows nothing of.
#[test]
fn a_tween_ends_when_a_saved_script_changes_its_field() {
    let script = |way: &str, seen: &str| {
        format!(
            "behaviour Probe {{\n    var way: {way};\n    var seen: text = \"\";\n    var end: text = \"\";\n    on ready {{ \
             let got_there = await tween(this.way, to: 100.0, time: 10s); this.end = $\"{{got_there}}\"; }}\n    \
             on fixed_tick(dt) {{ this.seen = $\"{{{seen}}}\"; }}\n}}"
        )
    };
    let mut game = Game::new(&script("f32 = 0.0", "this.way > 0.0"), "entity Probe { Probe probe {} }");
    game.steps(20);
    assert_eq!((game.text("seen").as_str(), game.text("end").as_str()), ("true", ""));
    // Only the field and who reads it are others, or the tween itself would be refused.
    let saved = script("vec2 = vec2(3.0, 4.0)", "this.way.x + this.way.y").replace("tween(this.way", "tween(this.other");
    let saved = saved.replace("var seen", "var other: f32 = 0.0;\n    var seen");
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Probe.hor", saved)]).unwrap();
    game.steps(5);
    assert_eq!((game.text("seen").as_str(), game.text("end").as_str()), ("7", "false"));
}

/// A thousand fields on their way cost no memory in a tick.
#[test]
#[cfg_attr(not(feature = "allocation-counts"), ignore = "needs the feature allocation-counts")]
fn a_tick_with_many_tweens_does_not_allocate() {
    let actors: String = (0..1000).map(|n| format!("entity A{n} {{ Probe probe {{}} }}\n")).collect();
    let mut game = Game::new(
        "behaviour Probe { var way: f32 = 0.0; on ready { tween(this.way, to: 100.0, time: 60s, ease: out_quad); } }",
        &actors,
    );
    let input = TickInput::default();
    game.steps(3);
    let counts = horizon::measure_thread_allocations(|| {
        for _ in 0..10 {
            game.host.step(&mut game.world, DT, &input).unwrap();
        }
    })
    .unwrap();
    assert!(counts.count <= 20, "{} allocations in 10 ticks of 1,000 tweens", counts.count);
}

/// The pictures, the map and the scripts are there once, however many ticks the history has. This counts memory and copies, and
/// time only where it is about many seconds. A copy of the pictures alone would be 75 MB a tick, and one of the map 200 KB.
/// What is left is 1.6 MB for these 302 entities and 3,000 functions, and more than that should be possible to share.
#[test]
fn the_history_has_no_copies_of_what_stays_the_same() {
    let still = (0..300).map(|n| {
        format!("entity S{n} {{ position: ({n}, 9), Sprite2D sprite {{ asset: \"assets/wide.png\" }}, Text2D label {{ text: \"still\" }} }}\n")
    });
    let scene = format!(
        "entity Probe {{ Probe probe {{}}, Sprite2D sprite {{ asset: \"assets/wide.png\" }} }}
        entity Cave {{ Tilemap2D map {{ asset: \"assets/cave.tiles.hor\" }} }}\n{}",
        still.collect::<String>()
    );
    let unused = (0..3000).map(|n| format!("func f{n}(a: int): int {{ if a > {n} {{ return a * {n}; }} return a + {n}; }}\n"));
    let script = format!(
        "{}behaviour Probe {{ on fixed_tick(dt) {{ me.position = me.position + vec2(1.0, 0.0); }} }}",
        unused.collect::<String>()
    );
    let row = format!("\"{}\", ", "#.".repeat(100));
    let cave = format!(
        "tiles {{ size: (8, 8), sets: {{ cave: {{ image: \"assets/flat.png\", kinds: {{ \"#\": {{ tile: (0, 0) }} }} }} }},
        layers: {{ ground: {{ rows: [{}] }} }} }}",
        row.repeat(200)
    );
    let files = vec![("assets/wide.png", png(256, 256)), ("assets/cave.tiles.hor", cave.into_bytes())];
    let mut game = Game::with(PROJECT, &script, &scene, None, files);
    const TICKS: usize = 256;
    game.host.record_history(TICKS);
    game.steps(3);
    let texture = |game: &Game, name: &str| {
        game.world.get::<SpriteRenderer>(game.entity(name)).unwrap().frame.as_ref().unwrap().texture.clone()
    };
    let before = texture(&game, "S7");
    // Without the feature `allocation-counts` the ticks run and nobody counts.
    if let Some(counts) = horizon::measure_thread_allocations(|| game.steps(TICKS - 3)) {
        let each = counts.kept / (TICKS as i64 - 3);
        // Five whole states of about 1.6 MB, and what each tick was given.
        assert!(each < 64 * 1024, "a tick keeps {each} bytes");
    }
    assert_eq!(game.host.programs_in_history(), 1);

    // Nothing has to go to the graphics card again either. The ticks up to the next whole state are compared with it, and with
    // all the pictures written out that alone took 40 seconds here.
    let clock = std::time::Instant::now();
    game.host.rewind_to_tick(&mut game.world, 5).unwrap();
    assert!(clock.elapsed().as_secs() < 15, "going back took {:?}", clock.elapsed());
    assert_eq!(texture(&game, "S7"), before);
    assert_eq!(game.world.transform(game.entity("Probe")).unwrap().position.x, 5.0);
    let map = game.world.get::<TileMapComponent>(game.entity("Cave")).unwrap().map().unwrap();
    assert_eq!((map.painted_at(0, 0, -1), map.painted_at(0, 1, -1)), (Some('#'), None));
}

#[test]
fn what_a_script_draws_is_there_for_its_ticks_and_no_part_of_the_game() {
    let game = |draws: bool| {
        let lines = if draws {
            r#"if this.tick == 2 { debug.line(me.position, vec2(9.0, 9.0), 0xff4040); debug.text(me.position, "here"); }
        if this.tick == 2 { debug.circle(me.position, 5.0, 0x40ff40, 100ms); }"#
        } else {
            ""
        };
        let script = format!("behaviour Probe {{ var tick: int = 0; on fixed_tick(dt) {{ this.tick += 1;\n{lines}\n}} }}");
        Game::new(&script, "entity Probe { Probe probe {} }")
    };
    let mut game = game(true);
    let count = |game: &Game| game.world.resources.get::<DebugDraw2D>().map_or(0, DebugDraw2D::len);
    game.host.record_history(60);
    let seen: Vec<_> = (0..10)
        .map(|_| {
            game.step();
            count(&game)
        })
        .collect();
    // 100 ms are six ticks and a bit, with the one that drew it.
    assert_eq!(seen, [0, 3, 1, 1, 1, 1, 1, 0, 0, 0]);
    // Hidden, they come and go as before, also when the world is another one.
    let is_shown = |game: &Game| game.world.resources.get::<DebugDraw2D>().unwrap().is_shown();
    assert!(is_shown(&game));
    game.host.show_drawings(Some(&game.world), false);
    assert!(!is_shown(&game));
    game.world.resources.remove::<DebugDraw2D>();
    game.host.rewind_to_tick(&mut game.world, 1).unwrap();
    game.step();
    assert_eq!((count(&game), is_shown(&game)), (3, false));
    game.host.show_drawings(Some(&game.world), true);
    assert!(is_shown(&game));
    game.steps(8);
    // Whoever looks at what was sees no more lines for it.
    let probe = game.entity("Probe");
    game.host.preview_replay(&mut game.world, DT, probe, 1, &Default::default()).unwrap();
    assert_eq!(count(&game), 0);
    // What there was goes on for as long as it was to, though nothing is drawn in between.
    game.host.rewind_to_tick(&mut game.world, 1).unwrap();
    game.steps(2);
    assert_eq!(count(&game), 1);
    game.host.preview_replay(&mut game.world, DT, probe, 2, &Default::default()).unwrap();
    assert_eq!(count(&game), 1);
    game.steps(3);
    assert_eq!(count(&game), 1);
    // A tick before has not drawn it.
    game.host.rewind_to_tick(&mut game.world, 1).unwrap();
    assert_eq!(count(&game), 0);
    game.steps(8);
    assert_eq!(count(&game), 0);
    let snapshot = |game: &Game| game.host.state_digest(&game.world).unwrap();
    let before = snapshot(&game);
    game.world.resources.get_or_default::<DebugDraw2D>().line(Vec2::ZERO, Vec2::ONE, horizon::core::Color::WHITE);
    assert_eq!(snapshot(&game), before);
}

/// Its scripts have no namespace, so each is on its own.
const ALONE: &str = "project { typing: loose }";
const IN_A: &str = "project { name: \"A\", version: 1.0.0, namespace: A }";

/// Nothing is imported in either script, as in a game that somebody writes.
#[test]
fn a_script_calls_the_engine_or_what_the_project_has_by_that_name() {
    let script = r#"namespace A;
behaviour Probe {
    var way: f32 = 0.0;
    var got: text = "";
    on ready {
        play_sound("assets/tone.wav");
        debug.line(me.position, vec2(9.0, 9.0), 0xff4040);
        tween(this.way, to: 8.0, time: 100ms);
        this.got = $"{own_or_not()}";
    }
}"#;
    let game = |more: &str| {
        let more = vec![("scripts/More.hor", format!("namespace A;\n{more}").into_bytes())];
        let mut game = Game::with(IN_A, script, "entity Probe { Probe probe {} }", None, more);
        game.steps(12);
        game
    };
    let usual = game("func own_or_not(): text => \"engine\";");
    assert_eq!((usual.text("got").as_str(), number(&usual, "way")), ("engine", 8.0));
    assert!(usual.loudest() > 0.0);
    // The other file has a `play_sound` of its own, which nobody hears.
    for public in ["", "public "] {
        let own = "var told = \"\";\nfunc own_or_not(): text => told;\n";
        let own = game(&format!("{own}{public}func play_sound(what: text) {{ told = what; }}"));
        assert_eq!((own.text("got").as_str(), number(&own, "way")), ("assets/tone.wav", 8.0), "{public}");
        assert_eq!(own.loudest(), 0.0, "{public}");
    }
}

/// A name in a file that the script doesn't see takes nothing away from it, and one that it asks for is the one it gets.
#[test]
fn only_what_a_script_sees_takes_the_place_of_the_engine() {
    let run = |manifest: &str, top: &str, other: &str| {
        let script = format!(
            r#"{top}
behaviour Probe {{
    var got: text = "";
    on ready {{
        let shown = new {{ debug: true }};
        debug.line(me.position, vec2(9.0, 9.0), 0xff4040);
        save("slot", "engine");
        this.got = $"{{load("slot")}}";
    }}
}}"#
        );
        let more = vec![("scripts/Other.hor", other.as_bytes().to_vec())];
        let mut game = Game::with(manifest, &script, "entity Probe { Probe probe {} }", None, more);
        game.steps(2);
        game.text("got")
    };
    let (project, load) = (IN_A, "func load(what: text): text => \"other\";");
    assert_eq!(run(project, "", &format!("namespace Other;\n{load}")), "engine");
    assert_eq!(run(ALONE, "", load), "engine");
    assert_eq!(run(project, "", &format!("private {load}")), "engine");
    assert_eq!(run(project, "", load), "other");
    assert_eq!(run(project, "using Other;", &format!("namespace Other;\n{load}")), "other");
    assert_eq!(run(project, "using Other.{ load };", &format!("namespace Other;\n{load}")), "other");
    assert_eq!(run(ALONE, "import { load } from \"Other.hor\";", &format!("public {load}")), "other");
}

/// A shot in every tick, and music that a script starts.
const SHOTS: &str = r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        play_sound("assets/tone.wav");
        scene.Horn.sound.play();
        if this.tick == 5 { scene.Music.sound.play(); }
        if this.tick == 7 { input.rumble(0.5, 1s); }
    }
}"#;
/// The music has a file of its own, because a fourth voice of one file ends the oldest.
const BAND: &str = r#"entity Probe { Probe probe {} }
    entity Horn { AudioSource2D sound { audio: "assets/tone.wav", spatialize: false } }
    entity Music { AudioSource2D sound { audio: "assets/song.wav", spatialize: false, loop: true } }"#;

#[test]
fn the_sounds_of_a_replay_are_not_heard_together() {
    let mut game = Game::new(SHOTS, BAND);
    game.host.record_history(60);
    game.steps(30);
    game.host.take_rumble();
    let probe = game.entity("Probe");
    game.host.replay_from_tick(&mut game.world, DT, probe, 1, &Default::default()).unwrap();
    assert_eq!(game.host.take_rumble(), None);
    let sounds = game.host.take_sounds();
    assert_eq!(sounds, [SoundRequest::Play(game.entity("Music"))], "only what goes on");
}

#[test]
fn a_preview_lets_the_sounds_play_on() {
    let mut game = Game::new(SHOTS, BAND);
    game.host.record_history(60);
    game.steps(10);
    game.loudest();
    let music = |game: &Game| {
        let source = game.world.get::<SceneAudioSource2D>(game.entity("Music")).unwrap();
        (source.source.handle(), source.playback_position())
    };
    let before = (music(&game), game.mixer.playing());
    assert!(before.0.1.is_some_and(|place| place > 0.0), "{before:?}");
    let probe = game.entity("Probe");
    game.host.preview_replay(&mut game.world, DT, probe, 1, &Default::default()).unwrap();
    assert_eq!((music(&game), game.mixer.playing()), before);
    // As the player does it for a click on an entity.
    game.host.last_pose_writer(&mut game.world, DT, probe);
    game.world.update(DT);
    assert_eq!((music(&game), game.mixer.playing()), before);
}

#[test]
fn a_script_gives_a_source_another_file() {
    let mut game = Game::new(
        r#"behaviour Probe {
    var tick: int = 0;
    on fixed_tick(dt) {
        this.tick += 1;
        if this.tick == 2 { scene.Horn.sound.audio = "assets/tone.wav"; scene.Horn.sound.play(); }
        if this.tick == 4 { scene.Horn.sound.audio = "assets/gone.wav"; scene.Horn.sound.play(); }
        if this.tick == 6 { play_sound("assets/tone.wav", at: vec2(sqrt(-1.0), 0.0)); }
    }
}"#,
        "entity Probe { Probe probe {} } entity Horn { AudioSource2D sound { spatialize: false } }",
    );
    game.host.record_history(60);
    game.steps(2);
    assert!(game.is_playing("Horn") && game.loudest() > 0.1);
    game.steps(2);
    let said = game.host.take_output();
    assert!(said.contains("AudioSource2D assets/gone.wav"), "{said}");
    // One that goes back has lost its sound, and has it again when it is to play.
    game.host.rewind_to_tick(&mut game.world, 1).unwrap();
    assert!(!game.is_playing("Horn"));
    game.steps(1);
    assert!(game.is_playing("Horn") && game.loudest() > 0.1);
    game.steps(4);
    game.mixer.stop_all();
    game.loudest();
    assert_eq!(game.loudest(), 0.0, "a place that is none is not everywhere");
    assert!(game.host.take_output().contains("play_sound assets/tone.wav"));
}

#[test]
fn a_script_shakes_the_gamepad_and_a_preview_does_not() {
    let mut game = Game::new(
        "behaviour Probe { var tick: int = 0; on fixed_tick(dt) { this.tick += 1; if this.tick == 2 { input.rumble(0.6, 200ms); } } }",
        "entity Probe { Probe probe {} }",
    );
    game.host.record_history(60);
    game.step();
    assert_eq!(game.host.take_rumble(), None);
    game.step();
    assert_eq!(game.host.take_rumble(), Some((0.6, 0.2)));
    let probe = game.entity("Probe");
    game.host.preview_replay(&mut game.world, DT, probe, 0, &Default::default()).unwrap();
    assert_eq!(game.host.take_rumble(), None);
}

#[test]
fn a_script_switches_full_screen_and_sees_how_the_window_is() {
    let mut game = Game::new(
        "behaviour Probe { var seen: text = \"\"; on fixed_tick(dt) { this.seen = $\"{is_fullscreen()}\"; if !is_fullscreen() { set_fullscreen(true); } } }",
        "entity Probe { Probe probe {} }",
    );
    game.host.record_history(60);
    let mut step = |fullscreen: bool| {
        game.host.step(&mut game.world, DT, &TickInput { fullscreen, ..TickInput::default() }).unwrap();
        (game.text("seen"), game.host.take_fullscreen())
    };
    assert_eq!(step(false), ("false".into(), Some(true)));
    assert_eq!(step(true), ("true".into(), None));
    assert_eq!(step(false), ("false".into(), Some(true)), "the player can leave it without the script");
    let probe = game.entity("Probe");
    game.host.preview_replay(&mut game.world, DT, probe, 0, &Default::default()).unwrap();
    assert_eq!(game.host.take_fullscreen(), None, "a preview changes no window");
}

#[test]
fn a_script_switches_simulate_ahead_and_a_preview_does_not() {
    let mut game = Game::new(
        "behaviour Probe { var tick: int = 0; on fixed_tick(dt) { this.tick += 1; if this.tick == 2 { simulate_ahead(true); simulate_ahead(false); } } }",
        "entity Probe { Probe probe {} }",
    );
    game.host.record_history(60);
    game.step();
    assert_eq!(game.host.take_simulate_ahead(), None);
    game.step();
    assert_eq!(game.host.take_simulate_ahead(), Some(false), "the last one counts");
    assert_eq!(game.host.take_simulate_ahead(), None);
    let probe = game.entity("Probe");
    game.host.preview_replay(&mut game.world, DT, probe, 0, &Default::default()).unwrap();
    assert_eq!(game.host.take_simulate_ahead(), None);
}

#[test]
fn a_camera_follows_the_entity_it_names() {
    let mut game = Game::new(
        "behaviour Probe { var tick: int = 0; on fixed_tick(dt) { this.tick += 1; me.position = vec2(this.tick as f32, 0.0); \
         if this.tick == 200 { destroy(me); } } }",
        r#"entity Probe { Probe probe {} }
        entity Camera { Camera2D view { follow: "Probe", viewport: (320, 180), damping: 8, deadzone: (24, 16) } }"#,
    );
    let place = |game: &Game| game.world.get::<Camera2DControllerComponent>(game.entity("Camera")).unwrap().camera.position;
    game.steps(8);
    assert_eq!(place(&game).x, 1.0, "it begins at the hero, who is still within the dead zone");
    game.host.record_history(300);
    game.steps(150);
    let there = place(&game);
    assert!(there.x > 100.0 && there.x < 158.0, "{there}");
    game.steps(100);
    let last = place(&game);
    game.steps(20);
    assert!(place(&game).x >= last.x && place(&game).x < 200.0, "it stays where the hero was");
    game.host.rewind_to_tick(&mut game.world, 100).unwrap();
    game.steps(58);
    assert!((place(&game) - there).length() < 1e-3, "{} instead of {there}", place(&game));
}

const KEYS: &str = r#"behaviour Probe {
    var shown: text = "";
    var jumps: int = 0;
    on ready { this.shown = $"{input.buttons_of(jump)[0]}"; }
    on fixed_tick(dt) {
        if input.pressed(jump) { this.jumps += 1; }
        if input.pressed(menu) { this.change(); }
        if input.pressed(use) { input.reset(jump); input.reset(use); }
    }
    func change() {
        this.shown = "Press a key";
        let button = await input.next_button();
        input.rebind(jump, button);
        this.shown = $"{input.buttons_of(jump)[0]} {input.buttons_of(use).length}";
    }
}"#;

#[test]
fn a_player_changes_a_key_and_finds_it_again() {
    let folder = std::env::temp_dir().join(format!("horizon-keys-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let start = |jump: &str| {
        let manifest = format!("project {{ name: \"Test\", namespace: Test, version: 0.1.0, typing: loose, actions: {{ jump: [{jump}], use: [E], menu: [M] }} }}");
        Game::of(&manifest, KEYS, "entity Probe { Probe probe {} }", Some(folder.join("save.json")))
    };
    let buttons = |game: &mut Game| {
        let all = game.host.take_buttons()?;
        Some(all.into_iter().filter(|(name, _)| ["jump", "use"].contains(&&**name)).map(|(_, list)| list).collect::<Vec<_>>())
    };
    let mut game = start("Space, Pad.A");
    game.host.record_history(60);
    assert_eq!(buttons(&mut game), Some(vec!["Space, Pad.A".into(), "E".into()]));
    // Without the update between two ticks, which is for the picture. The state counts it, and a replay has none.
    game.host.step(&mut game.world, DT, &TickInput::default()).unwrap();
    assert_eq!(buttons(&mut game), None, "nothing changed");
    assert_eq!(game.text("shown"), "Space");
    let press = |game: &mut Game, menu: bool, button: Option<&str>| {
        let input = TickInput::default().with("menu", 0.0, menu, menu).with("jump", 0.0, false, false);
        let input = TickInput { button: button.map(str::to_owned), ..input };
        game.host.step(&mut game.world, DT, &input).unwrap();
        game.host.wants_button()
    };
    // Escape changes nothing.
    assert!(press(&mut game, true, None));
    assert!(press(&mut game, false, None));
    assert!(!press(&mut game, false, Some("Escape")));
    assert_eq!((game.text("shown").as_str(), buttons(&mut game)), ("Space 1", None));
    assert!(press(&mut game, true, None));
    assert!(!press(&mut game, false, Some("E")));
    assert_eq!(game.text("shown"), "E 0");
    assert_eq!(buttons(&mut game), Some(vec!["E, Pad.A".into(), "".into()]));
    // The same ticks end in the same state.
    let end = game.host.tick();
    let state = game.host.state_digest(&game.world).unwrap();
    let probe = game.entity("Probe");
    game.host.replay_from_tick(&mut game.world, DT, probe, 1, &Default::default()).unwrap();
    assert_eq!((game.host.tick(), game.host.state_digest(&game.world).unwrap() == state), (end, true));
    drop(game);
    // The key stays changed when the project gives the action another one.
    let mut game = start("K");
    assert_eq!(buttons(&mut game), Some(vec!["E, Pad.A".into(), "".into()]));
    // Until the player wants those of the project.
    let input = TickInput::default().with("use", 0.0, true, true).with("jump", 0.0, false, false).with("menu", 0.0, false, false);
    game.host.step(&mut game.world, DT, &input).unwrap();
    assert_eq!(buttons(&mut game), Some(vec!["K".into(), "E".into()]));
    drop(game);
    let mut game = start("K, Pad.B");
    assert_eq!(buttons(&mut game), Some(vec!["K, Pad.B".into(), "E".into()]));
    drop(game);
    std::fs::write(folder.join("options.json"), "{ broken").unwrap();
    let mut game = start("K");
    assert_eq!(buttons(&mut game), Some(vec!["K".into(), "E".into()]));
    assert!(game.host.take_output().contains("Can't read the key bindings"));
    drop(game);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A limit ends the wait for a key, and the next key is for the game again.
#[test]
fn a_player_has_so_long_to_press_a_key() {
    const SCRIPT: &str = r#"behaviour Probe {
    var shown: text = "";
    on fixed_tick(dt) { if input.pressed(menu) { this.ask(); } }
    func ask() {
        this.shown = "Press a key";
        let button = try await input.next_button() within 5fr else "none";
        this.shown = $"{button}";
    }
}"#;
    let manifest = "project { name: \"Test\", namespace: Test, version: 0.1.0, typing: loose, actions: { menu: [M] } }";
    let mut game = Game::of(manifest, SCRIPT, "entity Probe { Probe probe {} }", None);
    let tick = |game: &mut Game, menu: bool, button: Option<&str>| {
        let input = TickInput::default().with("menu", 0.0, menu, menu);
        let input = TickInput { button: button.map(str::to_owned), ..input };
        game.host.step(&mut game.world, DT, &input).unwrap();
        (game.host.wants_button(), game.text("shown"))
    };
    let waits = (true, "Press a key".to_owned());
    assert_eq!(tick(&mut game, true, None), waits);
    assert_eq!(tick(&mut game, false, None), waits);
    assert_eq!(tick(&mut game, false, Some("E")), (false, "E".into()));
    assert_eq!(tick(&mut game, true, None), waits);
    for _ in 0..4 {
        assert_eq!(tick(&mut game, false, None), waits);
    }
    // The last moment is in time.
    assert_eq!(tick(&mut game, false, Some("Q")), (false, "Q".into()));
    assert_eq!(tick(&mut game, true, None), waits);
    for _ in 0..4 {
        assert_eq!(tick(&mut game, false, None), waits);
    }
    for _ in 0..3 {
        assert_eq!(tick(&mut game, false, None), (false, "none".into()));
    }
}

/// A routine that ends others in the tick in which they were to go on. They are among those whose time has come, and end
/// without a word all the same.
#[test]
fn a_routine_that_is_ended_in_the_middle_of_a_tick_is_no_fault() {
    const SCRIPT: &str = r#"behaviour Probe {
    var shown: text = "";
    on ready {
        let both = race(this.walk("a", 2), this.walk("b", 2));
        await 2fr;
        both.stop();
        this.shown += "stopped ";
        let first = await race(this.walk("c", 1), this.walk("d", 1), this.walk("e", 9));
        this.shown += $"won {first}";
    }
    func walk(name: text, frames: int): text {
        this.shown += $"{name}+ ";
        for (i in 0..frames) { await 1fr; }
        this.shown += $"{name}- ";
        name
    }
}"#;
    let mut game = Game::new(SCRIPT, "entity Probe { Probe probe {} }");
    for _ in 0..20 {
        game.host.step(&mut game.world, DT, &TickInput::default()).unwrap();
    }
    assert_eq!(game.text("shown"), "a+ b+ stopped c+ d+ e+ c- d- won c");
    assert!(game.host.fault().is_none());
    assert_eq!(game.host.take_output(), "");
}

/// Scripts that say in each tick what is to be played cost no memory for it, and neither does an entity that has a
/// sound and an animation and no script.
///
/// This fails since it was first run with the feature that counts, with 5,500 to 7,500 allocations in the ten ticks. In each tick
/// an entity with a sound takes one, because the name of its file is read to be compared, and a script takes two for the tuple
/// it adds to its place and three for `play`. All of them are given back, so a long run needs no more memory than a short one.
#[test]
#[ignore = "counts allocations and is known to fail: 1,285 in ten ticks, as with release 17"]
fn a_steady_tick_does_not_allocate() {
    let actors: String = (0..200)
        .map(|n| {
            format!(
                "entity A{n} {{ Sprite2D sprite {{ asset: \"assets/strip.sheet.hor\" }}, Animator2D animator {{}},
                AudioSource2D sound {{ audio: \"assets/tone.wav\" }}, {} }}\n",
                if n % 2 == 0 { "Probe probe {}" } else { "" }
            )
        })
        .collect();
    let mut game = Game::new(
        "behaviour Probe { on fixed_tick(dt) { me.position = me.position + (1.0 * dt, 0.0); me.animator.play(\"run\"); } }",
        &actors,
    );
    let input = TickInput::default();
    game.steps(3);
    let counts = horizon::measure_thread_allocations(|| {
        for _ in 0..10 {
            game.host.step(&mut game.world, DT, &input).unwrap();
        }
    })
    .unwrap();
    assert!(counts.count <= 20, "{} allocations in 10 ticks of 200 entities", counts.count);
}

/// A scene can take back what the behaviour says, and what it doesn't name keeps that.
#[test]
fn a_scene_gives_null_to_a_value_that_may_be_null() {
    let script = r#"behaviour Probe(limit: int? = 5, other: int? = 6) {
        var seen: text = "";
        on ready { this.seen = $"{limit == null} {other}"; }
    }"#;
    let mut game = Game::new(script, "entity Probe { Probe probe { limit: null } }");
    game.step();
    assert_eq!(game.text("seen"), "true 6");
}

/// A bit of everything that moves on between two whole states: physics, chance, tweens, animations that go on with each
/// picture, a camera, sounds, things that come and go, waiting and work on another core.
fn busy_game() -> Game {
    Game::with(
        PROJECT,
        r#"thread func work(n: int): int { var sum = 0; for i in 0..n { sum += i % 7; } return sum; }
behaviour Probe {
    var tick: int = 0;
    var log: text = "";
    var made: list = [];
    on ready { while true { await 130ms; this.log += $"w{this.tick} "; } }
    on fixed_tick(dt) {
        this.tick += 1;
        me.position = me.position + vec2(input.axis(move) * dt * 60.0, 0.0);
        scene.Body.sprite.visible = random.float(0.0, 1.0) > 0.4;
        if this.tick % 7 == 0 { this.made.push(spawn(prefabs.ball, at: me.position + vec2(random.float(-9.0, 9.0), 40.0))); }
        if this.tick % 23 == 0 && this.made.length > 0 { destroy(this.made.remove(0)); }
        if this.tick % 31 == 0 { scene.Horn.sound.play(); tween(scene.Body.position, to: vec2(random.float(0.0, 50.0), 4.0), time: 150ms); }
        if this.tick % 90 == 40 { scene.Song.sound.play(); }
        if this.tick % 11 == 0 { this.walks = this.walk(this.tick % 5); }
        if this.tick % 11 == 3 { this.hold(true); }
        if this.tick % 11 == 6 { this.hold(this.tick % 4 == 0); }
        if this.tick % 11 == 9 { this.walks?.stop(); }
    }
    var walks: Task? = null;
    func hold(paused: bool) { let walks = this.walks; if (walks != null) { walks.paused = paused; } }
    async func walk(n: int) {
        for i in 0..n { await 1fr; this.log += $"{n}.{i} "; }
        if (n > 0) { await race(this.walk(n - 1), 20ms); this.log += $"{n} "; }
    }
    func on_finished(clip: text) { this.log += $"{clip} "; }
}
behaviour Thinker {
    on ready { while true { let sum = await work(me.probe.tick * 50); me.probe.log += $"{sum}@{me.probe.tick} "; await 40ms; } }
}"#,
        r#"settings { gravity: (0, -300) }
        entity Probe { Probe probe {}, Thinker thinker {}, Animator2D animator {}, Sprite2D sprite { asset: "assets/strip.sheet.hor" } }
        entity Body { Sprite2D sprite { asset: "assets/strip.sheet.hor" }, Animator2D animator { clip: run, loop: true } }
        entity Horn { AudioSource2D sound { audio: "assets/tone.wav" } }
        entity Song { AudioSource2D sound { audio: "assets/song.wav", loop: true } }
        entity Eye { Camera2D view { viewport: (640, 360), damping: 6 } }
        entity Floor { position: (0, -20), RigidBody2D body { kind: static, box_size: (800, 10) } }"#,
        None,
        vec![(
            "prefabs/ball.prefab.hor",
            b"prefab 2d\nentity Ball { RigidBody2D body { box_size: (6, 6) }, Sprite2D sprite { asset: \"assets/flat.png\" } }".to_vec(),
        )],
    )
}

/// One tick of it, with pictures that come as they like before it.
fn busy_step(game: &mut Game, tick: u64) {
    for picture in 0..[1, 2, 0, 3][tick as usize % 4] {
        game.world.update(0.003 + 0.002 * picture as f32 + 0.0007 * (tick % 5) as f32);
    }
    // However busy the computer is, the work of a tick is done in the next one, so that two runs are the same.
    game.host.vm_mut().settle_worker_telemetry(std::time::Duration::from_secs(20));
    let axis = [0.0, 1.0, 1.0, -1.0][tick as usize / 9 % 4];
    let input = TickInput::default().with("move", axis, axis != 0.0, false);
    game.host.step(&mut game.world, DT, &input).unwrap_or_else(|error| panic!("{error}"));
}

#[test]
fn ticks_that_are_played_again_lead_to_the_same() {
    const TICKS: u64 = 200;
    let mut game = busy_game();
    game.host.record_history(500);
    game.host.keep_whole_every(60);
    // The beginning is kept in the first tick, after the pictures before it, and nobody can ask for it here.
    let mut states = vec![Vec::new()];
    for tick in 1..=TICKS {
        busy_step(&mut game, tick);
        states.push(game.host.state_digest(&game.world).unwrap());
        // As in the player, after the tick is kept.
        game.host.play_sounds(&mut game.world);
    }
    assert_eq!(game.host.whole_ticks(), [0, 60, 120, 180], "something came between");
    let log = game.text("log");
    assert!(log.contains('@') && log.contains('w'), "{log}");
    let heard = game.mixer.playing();
    let there = |game: &mut Game, tick: u64| {
        game.host.rewind_to_tick(&mut game.world, tick).unwrap();
        assert_eq!(game.host.tick(), tick);
        let is_same = tick == 0 || game.host.state_digest(&game.world).unwrap() == states[tick as usize];
        assert!(is_same, "tick {tick} is another one when it is played again");
    };
    // Backwards, forwards by one, and all over the place. The tick after the beginning says whether that was right.
    for tick in [199, 181, 180, 179, 178, 121, 59, 1, 0, 1, 2, 3, 60, 61, 62, 200, 7] {
        there(&mut game, tick);
    }
    assert!(game.mixer.playing() <= heard, "nothing begins to play over it");
    // From there on it is played once more, and goes the same way with the same input.
    for tick in 8..=TICKS {
        busy_step(&mut game, tick);
        assert!(game.host.state_digest(&game.world).unwrap() == states[tick as usize], "tick {tick} went elsewhere");
        game.host.play_sounds(&mut game.world);
    }
    assert_eq!(game.text("log"), log);
    let status = game.host.time_travel_status();
    assert!(status.is_kept);
    assert_eq!((status.differs, status.exact_from), (None, 0));
}

/// Something that nobody tells the history of, and that is no part of what the ticks were given.
#[test]
fn a_past_that_comes_out_another_way_is_said_and_not_shown() {
    let mut game = Game::new(
        "behaviour Probe { var sum: float = 0.0; on fixed_tick(dt) { this.sum += me.position.x; } }",
        "entity Probe { position: (1, 0), Probe probe {} }",
    );
    game.host.record_history(500);
    game.host.keep_whole_every(60);
    let probe = game.entity("Probe");
    let mut states = vec![game.host.state_digest(&game.world).unwrap()];
    for tick in 1..=130 {
        if tick == 31 {
            game.world.transform_mut(probe).unwrap().position.x = 1_000.0;
        }
        states.push(game.step_told());
    }
    // The last one comes back with the picture that followed it.
    states[130] = game.state();
    let there = |game: &mut Game, tick: u64| {
        assert_eq!(game.host.tick(), tick);
        assert!(game.host.state_digest(&game.world).unwrap() == states[tick as usize], "tick {tick} is another one");
    };
    // Nobody knows it yet, and the jump finds out.
    for (tick, shown) in [(45, 0), (45, 0), (100, 60), (59, 0), (130, 130), (125, 120), (60, 60)] {
        game.host.rewind_to_tick(&mut game.world, tick).unwrap();
        there(&mut game, shown);
        assert_eq!(game.host.time_travel_status().differs, Some(60));
    }
    for shown in [120, 130] {
        game.host.step_forward(&mut game.world, DT, &TickInput::default()).unwrap();
        there(&mut game, shown);
    }
    game.host.step_back(&mut game.world, 1).unwrap();
    there(&mut game, 120);
    let said = game.host.take_output();
    assert_eq!(said.matches("replay of tick 60 differs").count(), 1, "{said}");
    // No way is made up, and no other script is tried out from a tick that nobody knows.
    assert!(game.host.entity_trail(&mut game.world, probe).iter().all(|pose| pose.tick >= 120));
    assert!(game.host.preview_replay(&mut game.world, DT, probe, 100, &ReplayChange::default()).is_err());
    there(&mut game, 120);
    // The game goes on from there as ever.
    game.world.update(DT);
    game.steps(10);
    there(&mut game, 130);
}

/// Whoever asks for the way of an entity has the ticks up to now compared with the game as it is.
#[test]
fn a_comparison_says_nothing_about_the_ticks_after_it() {
    let mut game = Game::new(
        "behaviour Probe { var sum: float = 0.0; on fixed_tick(dt) { this.sum += me.position.x; } }",
        "entity Probe { position: (1, 0), Probe probe {} }",
    );
    game.host.record_history(500);
    game.host.keep_whole_every(60);
    let probe = game.entity("Probe");
    game.steps(20);
    assert_eq!(game.host.entity_trail(&mut game.world, probe).len(), 21);
    assert_eq!(game.host.time_travel_status().differs, None);
    game.steps(10);
    game.world.transform_mut(probe).unwrap().position.x = 1_000.0;
    game.steps(40);
    game.host.rewind_to_tick(&mut game.world, 45).unwrap();
    assert_eq!((game.host.tick(), game.host.time_travel_status().differs), (0, Some(60)));
}

#[test]
fn a_change_from_outside_is_not_played_across() {
    let mut game = Game::new(
        "behaviour Probe { var sum: int = 0; var step: int = 1; on fixed_tick(dt) { this.sum += this.step; } }",
        "entity Probe { Probe probe {} }",
    );
    game.host.record_history(200);
    game.host.keep_whole_every(60);
    let probe = game.entity("Probe");
    let sum = |game: &Game| game.host.script_field(game.entity("Probe"), "probe", "sum");
    game.steps(10);
    game.host.set_script_field(probe, "probe", "step", &Value::Number(100.0)).unwrap();
    game.steps(10);
    assert_eq!(sum(&game), Some(Value::Number(1_010.0)));
    assert_eq!(game.host.whole_ticks(), [0, 10]);
    for (tick, value) in [(9, 9.0), (11, 110.0), (15, 510.0), (4, 4.0), (20, 1_010.0)] {
        game.host.rewind_to_tick(&mut game.world, tick).unwrap();
        assert_eq!(sum(&game), Some(Value::Number(value)), "tick {tick}");
    }
    // A step of the world that belongs to no tick of the scripts.
    game.world.fixed_update(DT);
    game.steps(5);
    assert_eq!(game.host.whole_ticks(), [0, 10, 20]);
}

#[test]
fn a_history_ends_with_its_time_or_its_memory() {
    let scene: String = (0..200).map(|n| format!("entity P{n} {{ Probe probe {{}} }}\n")).collect();
    let game = || Game::new("behaviour Probe { on fixed_tick(dt) { me.position = me.position + vec2(dt, 0.0); } }", &scene);
    let mut timed = game();
    timed.host.record_time(std::time::Duration::from_secs(2));
    timed.host.keep_whole_every(60);
    timed.steps(1_000);
    let status = timed.host.time_travel_status();
    assert_eq!(status.range, Some((1_000 - 127, 1_000)));
    assert_eq!(status.held.as_secs_f32(), 127.0 * DT);
    assert!(status.bytes > 100_000, "{}", status.bytes);
    assert!(timed.host.rewind_to_tick(&mut timed.world, 872).is_err());
    timed.host.rewind_to_tick(&mut timed.world, 873).unwrap();

    let mut small = game();
    small.host.record_history(100_000);
    small.host.keep_whole_every(60);
    small.host.limit_history(status.bytes);
    small.steps(1_000);
    let now = small.host.time_travel_status();
    assert!(now.bytes <= status.bytes, "{} of {}", now.bytes, status.bytes);
    let (first, last) = now.range.unwrap();
    assert!(last == 1_000 && (1..=940).contains(&first), "{first}");
    // Even with room for nothing the ticks since the last whole state stay, or no script could show its mistake.
    small.host.limit_history(1);
    small.steps(130);
    let (first, last) = small.host.time_travel_status().range.unwrap();
    assert!(last == 1_130 && last - first <= 60, "{first}");
}

#[test]
fn many_entities_can_go_in_one_tick() {
    let script = "behaviour Foe { on fixed_tick(dt) { me.pose.position.x += 1.0; } }
behaviour Probe { var n: int = 0; on fixed_tick(dt) { this.n += 1; if this.n == 3 { for foe in world.query(foe) { destroy(foe); } } } }";
    let foe = |n: usize| format!("entity Foe{n} {{ tags: [foe], position: ({n}, 0), Foe foe {{}} }}\n");
    let mut game = Game::new(script, &format!("entity P {{ Probe probe {{}} }}\n{}", (0..6).map(foe).collect::<String>()));
    game.steps(6);
    let left: Vec<_> = game.world.iter().map(|(_, entity)| entity.name.clone()).collect();
    assert_eq!(left, ["P"]);
}

#[test]
fn a_line_from_outside_runs_in_the_game_and_leaves_nothing_behind() {
    fn ran(game: &mut Game, code: &str) -> Result<Option<String>, String> {
        game.host.run_outside(&mut game.world, code).map_err(|why| why.to_string())?;
        for _ in 0..5 {
            // A fault in the line is what `outside_end` tells.
            let _ = game.host.step(&mut game.world, DT, &TickInput::default());
            if let Some(end) = game.host.outside_end(&mut game.world) {
                return end;
            }
        }
        panic!("`{code}` is never over")
    }
    let script = |more: i32| format!("behaviour Probe {{ var n: int = 0; on fixed_tick(dt) {{ this.n += {more}; }} }}");
    let mut game = Game::new(&script(1), "entity P { position: (5, 6), Probe probe {} }");
    game.host.record_time(std::time::Duration::from_secs(10));
    game.steps(3);
    assert_eq!(ran(&mut game, "scene.P.probe.n >= 3"), Ok(Some("true".into())));
    assert_eq!(ran(&mut game, "[scene.P.position.x, 2.0]"), Ok(Some("[5, 2]".into())));
    // One statement alone is right with a semicolon and without.
    for (code, x) in [("scene.P.position = (40, 20)", 40.0), ("scene.P.position = (41, 20);", 41.0)] {
        assert_eq!(ran(&mut game, code), Ok(None), "{code}");
        game.steps(1);
        assert_eq!(game.world.transform(game.entity("P")).unwrap().position.x, x);
    }
    // The compiler sees one of them, the other only shows when it runs.
    for second in ["let count: int = \"three\";", "scene.P.probe.nothing = 2;"] {
        let wrong = ran(&mut game, &format!("scene.P.probe.n = 1;\n{second}")).unwrap_err();
        assert!(wrong.contains("line 2: ") && !wrong.contains("Outside"), "{wrong}");
    }
    let wrong = ran(&mut game, "scene.P.probe.n +").unwrap_err();
    assert!(wrong.contains("line 1: ") && !wrong.contains("Outside"), "{wrong}");
    let failed = ran(&mut game, "throw \"no\";").unwrap_err();
    assert_eq!(failed, "no");
    assert_eq!(game.world.iter().map(|(_, entity)| entity.name.clone()).collect::<Vec<_>>(), ["P"]);
    // Several values are read at once without a tick, and nothing in them is called.
    let read = |game: &Game, code: &str| Question::new(code).and_then(|asked| game.host.ask(&asked)).map(|answer| answer.text);
    let n = read(&game, "P.probe.n").unwrap();
    assert_eq!(read(&game, "[scene.P.probe.n, P.probe.n + 1 > 0, \"x\"]"), Ok(format!("[{n}, true, \"x\"]")));
    assert!(read(&game, "[P.probe.n, spawn(1)]").unwrap_err().contains("has side effects"));
    // Scripts that are saved afterwards still come into the game.
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Probe.hor", script(1000))]).unwrap();
    game.steps(2);
    assert_eq!(ran(&mut game, "scene.P.probe.n > 2000"), Ok(Some("true".into())));
    let said = game.host.take_output();
    assert!(!said.contains("taken away") && !said.contains('\u{2}'), "{said}");
}

#[test]
fn a_game_that_has_just_begun_can_go_back_and_look_at_its_crash_at_once() {
    let script = "behaviour Probe { var n: int = 0; var doors: list<int> = [1, 2, 3]; on fixed_tick(dt) { this.n += 1; if this.n == 5 { let door = this.doors[this.n]; this.n = door; } } }";
    let mut game = Game::new(script, "entity P { Probe probe {} }");
    game.host.record_time(std::time::Duration::from_secs(10));
    game.steps(4);
    // No whole state came since the first one, which is usual in the first second.
    assert_eq!(game.host.time_travel_status().range, Some((0, 4)));
    let fault = game.host.step(&mut game.world, DT, &TickInput::default()).expect_err("there are only three doors");
    assert_eq!(fault.tick, 5);
    // Nothing else runs before somebody asks.
    let stood = game.host.look_at_crash(&mut game.world).unwrap_or_else(|why| panic!("{why}"));
    assert!(stood[0].values.iter().any(|(name, value)| *name == "this" && value.contains("n: 5")), "{stood:?}");
    let again = game.host.try_again(&mut game.world, 0, 10, &[], false).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!((again.crashed, again.fault.map(|fault| fault.tick)), (5, Some(5)));
    game.host.rewind_to_tick(&mut game.world, 2).unwrap();
}

#[test]
fn a_state_comes_back_however_long_ago_it_was() {
    const LATER: u64 = 260;
    let mut game = busy_game();
    assert!(game.host.save_state(&mut game.world, "early").is_err(), "nobody allowed it");
    game.host.allow_states(true);
    game.host.record_history(20);
    game.host.keep_whole_every(7);
    let mut states = vec![Vec::new()];
    for tick in 1..=LATER {
        busy_step(&mut game, tick);
        states.push(game.host.state_digest(&game.world).unwrap());
        if tick == 50 {
            let made = game.host.save_state(&mut game.world, " early ").unwrap().expect("it is made at once");
            assert_eq!((made.name.as_str(), made.tick, made.scene.as_str()), ("early", 50, "scenes/Main.scene.hor"));
            assert!(made.bytes > 1_000 && game.host.state_in_history("early"), "{}", made.bytes);
        }
        if tick == 100 {
            game.host.save_state(&mut game.world, "late").unwrap();
            assert!(game.host.state_in_history("late") && !game.host.state_in_history("early"), "it has 20 ticks");
        }
        game.host.play_sounds(&mut game.world);
    }
    assert!(game.host.time_travel_status().range.unwrap().0 > 200, "the history has long forgotten them");
    assert!(!game.host.state_in_history("early") && game.host.refuses_state("early").is_none());
    assert!(game.host.load_state(&mut game.world, "never").is_err());
    assert_eq!(game.host.tick(), LATER);
    for (name, tick) in [("early", 50), ("late", 100), ("early", 50)] {
        assert_eq!(game.host.load_state(&mut game.world, name).unwrap().tick, tick);
        assert_eq!(game.host.time_travel_status().range, Some((tick, tick)));
        assert!(game.host.state_digest(&game.world).unwrap() == states[tick as usize], "{name} is another tick");
        // The other one has no place in it, although the history comes to a tick of that number.
        let other = if name == "early" { "late" } else { "early" };
        assert!(game.host.state_in_history(name) && !game.host.state_in_history(other));
        game.host.play_sounds(&mut game.world);
        for tick in tick + 1..=tick + 90 {
            busy_step(&mut game, tick);
            assert!(game.host.state_digest(&game.world).unwrap() == states[tick as usize], "tick {tick} after {name} went elsewhere");
            assert!(!game.host.state_in_history(other), "tick {tick} after {name} is not that of {other}");
            game.host.play_sounds(&mut game.world);
        }
        assert!(!game.host.state_in_history(name) && !game.host.state_in_history(other), "it has 20 ticks");
        // The history goes on from there.
        game.host.rewind_to_tick(&mut game.world, tick + 77).unwrap();
        assert!(game.host.state_digest(&game.world).unwrap() == states[tick as usize + 77]);
    }
    // Whoever loads one by mistake gets the game back that ran, and that one again.
    let (tick, now) = (game.host.tick(), game.host.state_digest(&game.world).unwrap());
    assert!(game.host.exchange_state(&mut game.world, "late", Some(" ")).is_err());
    game.host.exchange_state(&mut game.world, "late", Some("before")).unwrap();
    assert_eq!(game.host.tick(), 100);
    assert!(!game.host.state_in_history("before"));
    assert_eq!(game.host.exchange_state(&mut game.world, "before", Some("before")).unwrap().tick, tick);
    assert!(game.host.state_digest(&game.world).unwrap() == now, "the game that ran is another one");
    assert_eq!(game.host.exchange_state(&mut game.world, "before", None).unwrap().tick, 100);
    assert!(game.host.delete_state("before"));
    assert!(game.host.rename_state("early", "late").is_err());
    assert_eq!(game.host.rename_state("late", "last").unwrap().name, "last");
    assert!(game.host.delete_state("last") && !game.host.delete_state("late"));
    assert_eq!(game.host.states().map(|state| state.name.as_str()).collect::<Vec<_>>(), ["early"]);
}

#[test]
fn whoever_goes_back_to_before_a_script_was_saved_goes_on_with_the_saved_one() {
    let script = |step: i32| format!("behaviour Probe {{ var sum: int = 0; on fixed_tick(dt) {{ this.sum += {step}; }} }}");
    let mut game = Game::new(&script(1), "entity Probe { Probe probe {} }");
    game.host.allow_states(true);
    game.host.record_history(200);
    let sum = |game: &Game| game.host.script_field(game.entity("Probe"), "probe", "sum");
    game.steps(10);
    game.host.save_state(&mut game.world, "before").unwrap();
    game.host.reload_scripts(&mut game.world, &[ScriptSource::new("scripts/Probe.hor", script(100))]).unwrap();
    game.steps(10);
    assert_eq!(sum(&game), Some(Value::Number(1_010.0)));
    // To look at what was, the old ones run.
    game.host.rewind_to_tick(&mut game.world, 5).unwrap();
    assert_eq!(sum(&game), Some(Value::Number(5.0)));
    game.host.step_forward(&mut game.world, DT, &TickInput::default()).unwrap();
    assert_eq!(sum(&game), Some(Value::Number(6.0)));
    game.steps(2);
    assert_eq!(sum(&game), Some(Value::Number(206.0)), "the game goes on with the old script");
    game.host.load_state(&mut game.world, "before").unwrap();
    assert_eq!(sum(&game), Some(Value::Number(10.0)));
    game.steps(2);
    assert_eq!(sum(&game), Some(Value::Number(210.0)), "the state brought the old script back");
}

#[test]
fn a_state_waits_for_the_end_of_the_tick_when_nobody_knows_how_it_began() {
    let mut game = Game::new(
        "behaviour Probe {\n    var sum: int = 0;\n    on fixed_tick(dt) {\n        this.sum += 1;\n    }\n}",
        "entity Probe { Probe probe {} }",
    );
    game.host.allow_states(true);
    let mut seq = 0;
    let mut ask = |game: &mut Game, command: &str, arguments: serde_json::Value| {
        seq += 1;
        let message = serde_json::json!({"type":"request","seq":seq,"command":command,"arguments":arguments});
        game.host.debug_message(Some("/games/one"), &message);
    };
    let at = |lines: serde_json::Value| serde_json::json!({"source":{"path":"/games/one/scripts/Probe.hor"},"breakpoints":lines});
    ask(&mut game, "initialize", serde_json::json!({}));
    ask(&mut game, "attach", serde_json::json!({}));
    ask(&mut game, "configurationDone", serde_json::json!({}));
    game.steps(3);
    ask(&mut game, "setBreakpoints", at(serde_json::json!([{"line":4}])));
    game.steps(1);
    assert!(game.host.is_stopped());
    assert!(game.host.save_state(&mut game.world, "held").unwrap().is_none());
    assert_eq!(game.host.states().count(), 0);
    ask(&mut game, "setBreakpoints", at(serde_json::json!([])));
    ask(&mut game, "continue", serde_json::json!({"threadId":1}));
    game.steps(1);
    assert_eq!(game.host.states().map(|state| (state.name.as_str(), state.tick)).collect::<Vec<_>>(), [("held", 4)]);
}
