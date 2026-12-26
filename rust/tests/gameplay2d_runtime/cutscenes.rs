//! `cutscene.play` and `show` of a `Camera2D`.
use horizon::camera::{ActiveCamera2D, Letterbox};

use super::*;

/// The camera of the player, one that belongs to the cutscene, and two who act in it.
const SET: &str = r#"entity Probe { Probe probe {} }
entity Stage { Stage stage {} }
entity Gate { Sprite2D sprite {} }
entity Guard { Sprite2D sprite {} }
entity Near { Camera2D view { viewport: (320, 180) } }
entity Far { position: (200, 0), Camera2D view { viewport: (320, 180), zoom: 2, active: false } }"#;

/// A gate opens and its guard goes, each in its time.
const OPENS: &str = r#"await scene.Far.view.show(fade: 250ms, ease: in_out_sine);
        await tween(scene.Gate.position, to: vec2(0.0, 64.0), time: 1s);
        say("the gate is open");
        await 250ms;
        destroy(scene.Guard);
        scene.Gate.sprite.visible = false;"#;

/// The tick in which each of these games begins its cutscene.
const BEGINS: usize = 10;
/// In so many ticks that of [`OPENS`] is over and its bars are gone.
const ENOUGH: usize = 170;

/// A game that plays the cutscene `scene`, and in which `Stage` does `more` in each tick. `Probe` counts what the player does.
fn stage(options: &str, scene: &str, more: &str) -> Game {
    let script = format!(
        r#"var log: text = "";
func say(what: text) {{ log += $"{{what}}, "; }}
behaviour Probe {{
    var said: text = "";
    var plays: text = "";
    var jumps: int = 0;
    var way: f32 = 0.0;
    var pointer: f32 = 0.0;
    on fixed_tick(dt) {{
        this.said = log;
        this.plays = $"{{cutscene.playing}}";
        if input.pressed(jump) {{ this.jumps += 1; }}
        this.way += input.axis(move_x);
        this.pointer = input.pointer().x;
    }}
}}
behaviour Stage {{
    var tick: int = 0;
    var own: Task? = null;
    var playing: Task? = null;
    on fixed_tick(dt) {{
        this.tick += 1;
        if this.tick == {BEGINS} {{ this.begin(); }}
        {more}
    }}
    async func begin() {{
        let own = this.opening();
        let playing = cutscene.play(own, skip: jump, letterbox: true{options});
        this.own = own;
        this.playing = playing;
        // Whoever waits for a task that is stopped gets a mistake, also of this one.
        let was_through = try await playing else false;
        say($"play gave {{was_through}}");
    }}
    async func opening() {{
        {scene}
    }}
    async func other() {{ await 1fr; }}
}}"#
    );
    Game::new(&script, SET)
}

/// A tick in which the player goes to the right with the pointer at `pointer`, and presses `jump` or doesn't.
fn play(game: &mut Game, pointer: f32, jumps: bool) {
    let input = TickInput::default().with("move_x", 1.0, true, false).with("pointer_x", pointer, false, false);
    game.host.step(&mut game.world, DT, &input.with("jump", 0.0, jumps, jumps)).unwrap_or_else(|fault| panic!("{fault}"));
}

/// The same for all ticks up to this one.
fn play_to(game: &mut Game, tick: usize) {
    while game.host.tick() < tick as u64 {
        play(game, 0.0, false);
    }
}

fn shown(game: &Game) -> ActiveCamera2D {
    ActiveCamera2D::shown(&game.world).expect("no camera is shown")
}

/// The name of the entity through whose camera the game is shown.
fn seen_through(game: &Game) -> String {
    game.world.entity(shown(game).source.owner).unwrap().name.to_string()
}

fn bars(game: &Game) -> Option<f32> {
    game.world.resources.get::<Letterbox>().map(|bars| bars.share[1])
}

/// Where the gate is, whether it is still drawn, whether the guard is still there, and what the player looks through.
fn set(game: &Game) -> (Vec2, bool, bool, String) {
    let gate = game.entity("Gate");
    let is_drawn = game.world.get::<SpriteRenderer>(gate).unwrap().visible;
    (game.world.transform(gate).unwrap().position, is_drawn, game.world.find("Guard").is_some(), seen_through(game))
}

/// That the player has everything back: the controls, the camera, and the whole of the view.
fn is_back(game: &mut Game, what: &str) {
    assert_eq!((game.text("plays").as_str(), seen_through(game).as_str(), bars(game)), ("false", "Near", None), "{what}");
    assert!(!game.host.is_skipping(), "{what}");
    let before = (number(game, "jumps"), number(game, "way"));
    play(game, 0.75, true);
    let now = (number(game, "jumps") - before.0, number(game, "way") - before.1, number(game, "pointer"));
    assert_eq!(now, (1.0, 1.0, 0.75), "{what}");
}

#[test]
fn a_cutscene_takes_the_controls_and_the_camera_and_gives_them_back() {
    let mut game = stage("", OPENS, "");
    play_to(&mut game, BEGINS - 1);
    play(&mut game, 0.25, true);
    // It begins in the middle of that tick, for which the player still had the controls.
    assert_eq!((number(&game, "jumps"), number(&game, "way"), number(&game, "pointer")), (1.0, BEGINS as f64, 0.25));
    for tick in BEGINS + 1..60 {
        play(&mut game, tick as f32, false);
    }
    assert_eq!((game.text("plays").as_str(), seen_through(&game).as_str(), bars(&game)), ("true", "Far", Some(1.0)));
    // Nothing is pressed any more, and the pointer stands where it was when the first tick of the cutscene began.
    let pointer = (BEGINS + 1) as f64;
    assert_eq!((number(&game, "jumps"), number(&game, "way"), number(&game, "pointer")), (1.0, BEGINS as f64, pointer));
    assert!(!game.host.is_skipping());
    play_to(&mut game, ENOUGH);
    assert_eq!(game.text("said"), "the gate is open, play gave true, ");
    assert_eq!(set(&game), (Vec2::new(0.0, 64.0), false, false, "Near".into()));
    is_back(&mut game, "through");
    assert_eq!(game.host.take_output(), "");
}

/// Nobody writes the end of a cutscene twice, so it may make no difference when somebody skips it, and how.
#[test]
fn a_cutscene_that_is_skipped_or_stopped_halfway_leaves_everything_as_at_its_end() {
    let mut whole = stage("", OPENS, "");
    play_to(&mut whole, ENOUGH);
    // In the first tick, in the fade of the camera, in the middle of the way of the gate, and in the wait after it.
    for tick in [BEGINS + 1, 20, 50, 95] {
        for is_stopped in [false, true] {
            let what = format!("{} in tick {tick}", if is_stopped { "stopped" } else { "skipped" });
            let more = format!("if this.tick == {tick} {{ this.playing?.stop(); }}");
            let mut game = stage("", OPENS, if is_stopped { &more } else { "" });
            play_to(&mut game, tick - 1);
            assert!(!game.host.is_skipping(), "{what}");
            let was_open = !game.text("said").is_empty();
            assert_eq!(was_open, tick == 95, "{what}");
            play(&mut game, 0.0, !is_stopped);
            assert!(game.host.is_skipping(), "{what}");
            let mut skipped = 0;
            while game.host.is_skipping() {
                play(&mut game, 0.0, false);
                skipped += 1;
                assert!(skipped < ENOUGH, "{what}");
            }
            // The scripts have as many ticks for it as without skipping. Whoever waited has heard of it when the view is back.
            assert_eq!(bars(&game), None, "{what}");
            play(&mut game, 0.0, false);
            // A task that is stopped is over at once, and what the scene still has to do comes behind that.
            let said = if is_stopped && !was_open { "play gave false, the gate is open, " } else { "the gate is open, play gave false, " };
            assert_eq!(game.text("said"), said, "{what}");
            assert_eq!(number(&game, "jumps"), 0.0, "{what}: the hero jumps with the button that skips");
            assert_eq!(set(&game), set(&whole), "{what}");
            is_back(&mut game, &what);
            assert_eq!(game.host.take_output(), "", "{what}");
        }
    }
}

/// Whatever ends it, nobody may be left without controls.
#[test]
fn a_cutscene_that_breaks_off_gives_everything_back() {
    let halfway = "await scene.Far.view.show(); await tween(scene.Gate.position, to: vec2(0.0, 64.0), time: 1s); say(\"open\");";
    let breaks = "await scene.Far.view.show(); await 250ms; let none: list<int> = []; say($\"{none[3]}\");";
    for (what, scene, more, said) in [
        ("its own task is stopped", halfway, "if this.tick == 40 { this.own?.stop(); }", "play gave false, "),
        ("a mistake", breaks, "", "play gave false, "),
        // Who waited is gone too.
        ("its entity is gone", halfway, "if this.tick == 40 { destroy(me); }", ""),
    ] {
        let mut game = stage("", scene, more);
        play_to(&mut game, 25);
        assert_eq!((game.text("plays").as_str(), seen_through(&game).as_str()), ("true", "Far"), "{what}");
        play_to(&mut game, 80);
        assert_eq!(game.text("said"), said, "{what}");
        let height = game.world.transform(game.entity("Gate")).unwrap().position.y;
        assert!(height < 64.0, "{what}: {height}");
        is_back(&mut game, what);
        // A mistake that nobody waited for is told a second later.
        play_to(&mut game, 110);
        let output = game.host.take_output();
        assert_eq!(output.matches("Task 'Stage.opening' failed").count(), usize::from(what == "a mistake"), "{what}: {output}");
    }
}

/// Somebody who dies or is taken away while the cutscene waits for them. It goes on, and it can ask what happened.
#[test]
fn a_cutscene_goes_on_without_somebody_who_is_gone() {
    let scene = r#"let is_there = await tween(scene.Guard.position, to: vec2(50.0, 0.0), time: 1s);
        say($"the guard {is_there}");
        await tween(scene.Gate.position, to: vec2(0.0, 64.0), time: 250ms);"#;
    for skips_in in [None, Some(20), Some(45)] {
        let mut game = stage("", scene, "if this.tick == 40 { destroy(scene.Guard); }");
        while game.host.tick() < 110 {
            let is_pressed = skips_in == Some(game.host.tick() + 1);
            play(&mut game, 0.0, is_pressed);
        }
        let end = if skips_in.is_some() { "play gave false" } else { "play gave true" };
        assert_eq!(game.text("said"), format!("the guard false, {end}, "), "skipped in {skips_in:?}");
        assert_eq!(game.world.transform(game.entity("Gate")).unwrap().position.y, 64.0);
        is_back(&mut game, &format!("skipped in {skips_in:?}"));
        assert_eq!(game.host.take_output(), "");
    }
}

#[test]
fn a_player_can_keep_the_controls() {
    let mut game = stage(", controls: true", OPENS, "");
    play_to(&mut game, 39);
    play(&mut game, 0.5, false);
    assert_eq!((number(&game, "way"), number(&game, "pointer"), game.text("plays").as_str()), (40.0, 0.5, "true"));
    // Whoever takes an action that the game has for something else wants both.
    play(&mut game, 0.5, true);
    assert_eq!((number(&game, "jumps"), game.host.is_skipping()), (1.0, true));
}

/// A key that a cutscene waits for itself is heard, or it could never go on.
#[test]
fn a_cutscene_can_wait_for_a_key() {
    let mut game = stage("", "say($\"{await input.next_button()}\");", "");
    play_to(&mut game, 30);
    assert!(game.host.wants_button());
    let input = TickInput { button: Some("E".into()), ..TickInput::default() };
    game.host.step(&mut game.world, DT, &input).unwrap();
    play_to(&mut game, 35);
    assert_eq!(game.text("said"), "E, play gave true, ");
}

/// A stored game couldn't go on in the middle of a cutscene, and two of them would both want the controls.
#[test]
fn one_cutscene_plays_at_a_time_and_nothing_is_saved_meanwhile() {
    let more = r#"if this.tick == 20 {
            try { cutscene.play(this.other()); } catch (error) { say(error.message); }
            try { save("gold", 3); } catch (error) { say(error.message); }
        }
        if this.tick == 130 {
            say($"{load("gold")}");
            save("gold", 4);
            say($"{load("gold")}");
        }"#;
    let mut game = stage("", OPENS, more);
    play_to(&mut game, ENOUGH);
    let expected = "A cutscene plays already. `await` its `play` first, or ask `cutscene.playing`., \
                    Nothing can be saved while a cutscene plays. Save before it, or once its `play` is over., \
                    the gate is open, play gave true, null, 4, ";
    assert_eq!(game.text("said"), expected);
    is_back(&mut game, "through");
}

/// The next one can begin where the last one ended, also when that was skipped. Nothing of the first one may stay.
#[test]
fn a_cutscene_can_follow_another() {
    let more = "if this.tick == 90 { this.begin(); }";
    for skips in [false, true] {
        let mut game = stage("", "await scene.Far.view.show(); await 500ms;", more);
        play_to(&mut game, 20);
        play(&mut game, 0.0, skips);
        play_to(&mut game, 80);
        let first = if skips { "play gave false, " } else { "play gave true, " };
        assert_eq!((game.text("said").as_str(), game.text("plays").as_str()), (first, "false"));
        play_to(&mut game, 100);
        assert_eq!((game.text("plays").as_str(), seen_through(&game).as_str(), game.host.is_skipping()), ("true", "Far", false));
        play_to(&mut game, ENOUGH);
        assert_eq!(game.text("said"), format!("{first}play gave true, "));
        is_back(&mut game, "the second one");
    }
}

/// One that waits for something that doesn't come would hold a black screen for ever.
#[test]
fn a_skipped_cutscene_without_an_end_is_stopped() {
    let mut game = stage("", "await scene.Far.view.show(); while true { await 1fr; }", "");
    let mut seconds = 0.0;
    play_to(&mut game, 20);
    play(&mut game, 0.0, true);
    while game.host.is_skipping() && seconds < 200.0 {
        // Long ticks, so that there are fewer.
        game.host.step(&mut game.world, 0.25, &TickInput::default()).unwrap();
        seconds += 0.25;
    }
    assert!((119.0..122.0).contains(&seconds), "{seconds}");
    play(&mut game, 0.0, false);
    assert_eq!(game.text("said"), "play gave false, ");
    is_back(&mut game, "without an end");
    let said = game.host.take_output();
    assert!(said.contains("The cutscene went on for 120 seconds"), "{said}");
}

/// What somebody sees and hears of it in a tick.
fn moment(game: &Game) -> (String, [f32; 3], Option<f32>, f32, bool) {
    let camera = shown(game).camera;
    let gate = game.world.transform(game.entity("Gate")).unwrap().position;
    (game.text("said"), [camera.position.x, camera.position.y, camera.zoom], bars(game), gate.y, game.host.is_skipping())
}

#[test]
fn going_back_leads_into_the_middle_of_a_cutscene() {
    let mut game = stage("", OPENS, "");
    game.host.record_history(300);
    let tick = |game: &mut Game| {
        let is_pressed = game.host.tick() + 1 == 60;
        play(game, 0.0, is_pressed);
        moment(game)
    };
    let all: Vec<_> = (0..ENOUGH).map(|_| tick(&mut game)).collect();
    assert_eq!(all.last().unwrap().0, "the gate is open, play gave false, ");
    // Before it, in the fade, in the middle of it, while it is skipped, and once it is over.
    for back in [5, 18, 40, 70, 140] {
        game.host.rewind_to_tick(&mut game.world, back as u64).unwrap();
        assert_eq!(moment(&game), all[back - 1], "tick {back}");
        for (at, expected) in all.iter().enumerate().skip(back) {
            assert_eq!(&tick(&mut game), expected, "tick {} after going back to {back}", at + 1);
        }
    }
}

/// Of what is skipped nothing is heard, or a minute of steps and shots would come at once. Music that began in it plays on.
#[test]
fn what_is_skipped_is_silent_but_for_what_goes_on() {
    let sounds = r#"entity Shot { AudioSource2D sound { audio: "assets/tone.wav", spatialize: false } }
        entity Song { AudioSource2D sound { audio: "assets/song.wav", loop: true, spatialize: false } }"#;
    let script = r#"behaviour Probe {
    on ready { cutscene.play(this.fight(), skip: jump); }
    async func fight() {
        await 500ms;
        scene.Shot.sound.play();
        play_sound("assets/tone.wav");
        await 500ms;
        scene.Song.sound.play();
    }
}"#;
    for skips in [false, true] {
        let mut game = Game::new(script, &format!("entity Probe {{ Probe probe {{}} }} {sounds}"));
        let mut loudest: f32 = 0.0;
        for tick in 0..60 {
            let input = TickInput::default().with("jump", 0.0, skips && tick == 5, skips && tick == 5);
            game.host.step(&mut game.world, DT, &input).unwrap();
            game.host.play_sounds(&mut game.world);
            game.world.update(DT);
            loudest = loudest.max(game.loudest());
        }
        assert_eq!(loudest > 0.1, !skips, "{loudest}");
        game.steps(20);
        assert!(game.is_playing("Song"), "skipped: {skips}");
    }
}

/// Plays `ticks`, and gives through which camera the game is shown after each, and where its view is.
fn views(game: &mut Game, ticks: usize) -> Vec<(String, f32, f32)> {
    let view = |game: &mut Game| {
        play(game, 0.0, false);
        let camera = shown(game).camera;
        (seen_through(game), camera.position.x, camera.zoom)
    };
    (0..ticks).map(|_| view(game)).collect()
}

/// A script that shows cameras. `said` has what each of them gave.
fn shows(body: &str) -> Game {
    let script = format!(
        r#"behaviour Probe {{
    var tick: int = 0;
    var said: text = "";
    var task: Task? = null;
    on fixed_tick(dt) {{ this.tick += 1; {body} }}
    async func far() {{ let task = scene.Far.view.show(fade: 1s); this.task = task; this.say("far", try await task else false); }}
    async func near() {{ this.say("near", await scene.Near.view.show(fade: 500ms, ease: out_quad)); }}
    async func cut() {{ this.say("cut", await scene.Far.view.show()); }}
    func say(what: text, gave: bool) {{ this.said += $"{{what}} {{gave}} in {{this.tick}} "; }}
    func hold(paused: bool) {{ let task = this.task; if task != null {{ task.paused = paused; }} }}
}}
behaviour Stage {{ }}"#
    );
    Game::new(&script, SET)
}

#[test]
fn a_camera_is_shown_at_once_or_softly() {
    let mut game = shows("if this.tick == 4 { this.cut(); }");
    let seen = views(&mut game, 8);
    assert_eq!(seen[2], ("Near".into(), 0.0, 1.0));
    assert!(seen[3..].iter().all(|view| *view == ("Far".into(), 200.0, 2.0)), "{seen:?}");
    // It waited to the end of the tick, and goes on in front of the hook that counts the next one.
    assert_eq!(game.text("said"), "cut true in 4 ");

    let mut game = shows("if this.tick == 4 { this.far(); }");
    let seen = views(&mut game, 80);
    // One second is 64 ticks, and the way is an even one.
    for (at, (name, x, zoom)) in seen.iter().enumerate().skip(4) {
        let share = ((at - 3) as f32 / 64.0).min(1.0);
        assert_eq!(name, "Far");
        assert!((x - 200.0 * share).abs() < 0.01 && (zoom - 1.0 - share).abs() < 1e-3, "tick {}: {x} {zoom}, {share}", at + 1);
    }
    // It is there at the end of that tick, and whoever waited goes on in front of the hook that counts the next one.
    assert_eq!(game.text("said"), "far true in 67 ");
}

/// Somebody who shows another camera in the middle of a fade. The view may not jump, and who waited for the first one learns
/// that it never got there.
#[test]
fn a_fade_goes_on_to_another_camera_from_where_it_is() {
    let mut game = shows("if this.tick == 4 { this.far(); } if this.tick == 36 { this.near(); }");
    let seen = views(&mut game, 80);
    assert!((seen[34].1 - 96.9).abs() < 0.1, "{:?}", seen[34]);
    for pair in seen.windows(2) {
        // `out_quad` begins twice as quick as an even way: 100 units in half a second.
        assert!((pair[1].1 - pair[0].1).abs() < 6.5, "{pair:?}");
    }
    assert_eq!(seen[79], ("Near".into(), 0.0, 1.0));
    let said = game.text("said");
    assert!(said.starts_with("far false in 3") && said.contains("near true in 6"), "{said}");
}

#[test]
fn a_fade_can_be_stopped_and_paused() {
    let mut game = shows("if this.tick == 4 { this.far(); } if this.tick == 20 { this.task?.stop(); }");
    let seen = views(&mut game, 30);
    assert!(seen[18].1 < 60.0, "{:?}", seen[18]);
    assert_eq!(seen[21], ("Far".into(), 200.0, 2.0), "there is nothing to be seen halfway");

    let pause = "if this.tick == 4 { this.far(); } if this.tick == 20 { this.hold(true); } if this.tick == 50 { this.hold(false); }";
    let mut game = shows(pause);
    let seen = views(&mut game, 110);
    assert_eq!(seen[25], seen[45]);
    assert!(seen[25].1 > 10.0 && seen[25].1 < 60.0, "{:?}", seen[25]);
    assert_eq!(game.text("said"), "far true in 97 ");
}

#[test]
fn a_camera_that_is_switched_off_is_not_shown() {
    let mut game = shows("if this.tick == 4 { scene.Far.view.enabled = false; } if this.tick == 6 { this.cut(); this.far(); }");
    let seen = views(&mut game, 12);
    assert!(seen.iter().all(|view| view.0 == "Near"), "{seen:?}");
    assert_eq!(game.text("said"), "cut false in 6 far false in 6 ");
    let said = game.host.take_output();
    assert_eq!(said, "`show`: the camera of `Far` is switched off, so nothing can be seen through it.\n");
}
