//! `world.load_around`, which waits until the cells around a place are there.
use std::time::{Duration, Instant};

use horizon::{gameplay::script_uses, scene3d::streaming::authored};

use super::*;

/// Asks for the place in its first tick, and `after` is what it finds there.
fn script(place: &str) -> String {
    format!(
        r#"behaviour Probe {{
    var answer: text = "";
    on ready {{ this.look(); }}
    async func look() {{
        let there = await world.load_around({place});
        this.answer = there ? "there" : "not there";
    }}
}}"#
    )
}

/// Two blocks 3 km from each other, and the camera at one of them.
const VALLEY: &str = "
entity Eye { Camera3D camera {} }
entity Probe { Probe probe {} }
entity Land { Streaming3D streaming { distance: 128 } }
entity Near { position: (10, 0, 0), PrototypeBlock3D block { size: (4, 4, 4) } }
entity Far { position: (3000, 0, 0), PrototypeBlock3D block { size: (4, 4, 4) } }";

/// The same as [`Game::new`], with the scene in cells as the player has it.
fn in_cells(script: &str) -> (Game, SceneAssets) {
    let files = Files::scene(script, VALLEY);
    let assets = files.assets("scenes/Main.scene.hor");
    let host = on_the_vm(files.project(), Some(assets.clone()));
    let spec = Arc::new(assets.scene_spec("scenes/Main.scene.hor").unwrap());
    let mut world = World::new();
    world.resources.insert(assets.clone());
    let uses = script_uses(host.sources(), &spec, Some(&assets));
    let report = authored::apply(&mut world, &spec, host.registry(), Some(&assets), &uses);
    assert!(report.is_clean(), "{report:?}");
    world.initialize_all();
    (Game { host, world }, assets)
}

fn until_answered(game: &mut Game, assets: &SceneAssets) -> String {
    let began = Instant::now();
    loop {
        authored::update(&mut game.world, game.host.registry(), Some(assets));
        game.step();
        let answer = game.text("answer");
        if !answer.is_empty() {
            return answer;
        }
        assert!(began.elapsed() < Duration::from_secs(20), "it never ends");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_script_waits_for_the_part_of_a_scene_it_goes_to() {
    let (mut game, assets) = in_cells(&script("vec3(3000, 0, 0)"));
    assert!(game.world.find("Far").is_none(), "nothing has asked for it");
    assert!(game.world.find("Probe").is_some(), "a script runs on it");
    assert_eq!(until_answered(&mut game, &assets), "there");
    assert!(game.world.find("Far").is_some());
    assert!(game.world.find("Near").is_some(), "the camera is still there");
}

#[test]
fn a_place_outside_of_the_scene_is_not_there() {
    let (mut game, assets) = in_cells(&script("vec3(90000, 0, 0)"));
    assert_eq!(until_answered(&mut game, &assets), "not there");
}

#[test]
fn a_small_scene_has_every_place() {
    let mut game = Game::new(&script("vec3(5, 0, 0)"), "entity Probe { Probe probe {} }");
    (0..3).for_each(|_| game.step());
    assert_eq!(game.text("answer"), "there");
}

#[test]
fn an_entity_that_a_script_names_is_there_from_the_start() {
    let script = "behaviour Probe { on ready { scene.Far.enabled = false; } }";
    let (game, _) = in_cells(script);
    assert!(game.world.find("Far").is_some());
}
