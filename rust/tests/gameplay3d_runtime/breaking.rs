//! What scripts do with things that break: `shatter`, `broken`, `on_break` and `physics3d.explode`. The chunks are cut here, because
//! no assets are cooked in these tests.
use horizon::{
    blockout3d::{BlockShape, BlockSpec, pieces::{Cutting, cut, serial}},
    components3d::Breakable3D,
    physics3d::{Bond3D, Breakable3DSetup, Fragment3D, Fragments3D, ShapeData, ShapeKey},
};

use super::*;

const WALL: Vec3 = Vec3::new(3.0, 2.0, 0.3);
const CRATE: Vec3 = Vec3::ONE;

/// A wall that says what is told to it.
const YARD: &str = "
entity Floor { position: (0, -0.5, 0), PrototypeBlock3D block { size: (60, 1, 60) } }
entity Probe { position: (0, 1, 0), Probe probe {}, PrototypeBlock3D block { size: (3, 2, 0.3) }, Breakable3D breaks {} }
entity Ball {
    position: (0, 1.2, 3),
    RigidBody3D body { mass: 80 },
    Collider3D hull { shape: sphere, radius: 0.25 },
}";

/// A script on the wall that counts the ticks and does `body` in each.
fn script(body: &str) -> String {
    format!(
        r#"behaviour Probe {{
    var tick: int = 0;
    var log: text = "";
    var impulse: float = 0.0;
    var chunks: int = 0;
    var broken: float = 0.0;
    var broken_in: int = 0;
    on fixed_tick(dt) {{
        this.tick += 1;
        this.broken = me.breaks.broken;
        if this.broken > 0.5 && this.broken_in == 0 {{ this.broken_in = this.tick; }}
        {body}
    }}
    func on_break(impact) {{
        let who = impact.entity == null ? "nobody" : impact.entity.name;
        this.log += $"{{this.tick}} {{who}}, ";
        if this.impulse == 0 {{ this.impulse = impact.impulse; }}
        this.chunks += impact.chunks;
    }}
}}"#
    )
}

/// Cuts what `name` breaks into and tells physics.
fn cut_up(game: &mut Game, name: &str, size: Vec3) {
    let mesh = BlockSpec { shape: BlockShape::Box, size }.mesh();
    let cut = cut(&mesh, &Cutting { pieces: 24, seed: 7, ..Cutting::default() }, &serial).expect("a box can be cut");
    let pieces = cut.pieces.iter().map(|piece| Fragment3D {
        points: piece.hull.points.clone(),
        triangles: piece.hull.triangles.clone(),
        middle: piece.middle,
        volume: piece.volume,
        length: piece.length,
    });
    let bonds = cut.bonds.iter().map(|bond| Bond3D { pieces: bond.pieces, area: bond.area, middle: bond.middle });
    let fragments = Fragments3D { pieces: pieces.collect(), bonds: bonds.collect(), scale: Vec3::ONE };
    let key = ShapeKey([size.x as u8 + 1; 32]);
    let id = game.entity(name);
    let physics = game.world.resources.get_or_default::<Physics3D>();
    physics.shapes_mut().insert(key, ShapeData::Fragments(fragments));
    let stone = Breakable3DSetup {
        pieces: key,
        toughness: 1500.0,
        density: 2400.0,
        friction: 0.7,
        restitution: 0.05,
        span: 0.0,
        stays: 0.0,
        anchored: vec![],
    };
    physics.set_breakable(id, &stone);
}

fn yard(body: &str) -> Game {
    let mut game = Game::new(&script(body), YARD);
    cut_up(&mut game, "Probe", WALL);
    game
}

fn is_broken(game: &Game, name: &str) -> bool {
    game.world.get::<Breakable3D>(game.entity(name)).unwrap().is_broken()
}

#[test]
fn a_script_is_told_who_broke_something_and_how_much_of_it_is_gone() {
    let mut game = yard("if this.tick == 2 { scene.Ball.body.apply_impulse(vec3(0.0, 0.0, -1600.0)); }");
    (0..60).for_each(|_| game.step());
    let log = game.text("log");
    let (tick, who) = log.split_once(' ').expect("the wall breaks");
    let tick: u32 = tick.parse().unwrap();
    // 2.6 metres at 20 metres a second. A script hears of it before its own tick counts on.
    assert!((8..13).contains(&tick) && who.starts_with("Ball, "), "{log}");
    assert!(game.number("impulse") > 100.0 && game.number("chunks") >= 1.0, "{} {}", game.number("impulse"), game.number("chunks"));
    let own = game.world.get::<Breakable3D>(game.entity("Probe")).unwrap().broken();
    assert!(own > 0.0 && own < 1.0, "{own} of it is gone");
    // The script saw what the tick before left.
    assert!((game.number("broken") - f64::from(own)).abs() < 0.05, "{} instead of {own}", game.number("broken"));
    assert_eq!(game.host.take_output(), "");
}

#[test]
fn a_script_breaks_something() {
    // Without anything all of it falls apart, at once and wherever the place is.
    for (call, all) in [("shatter()", true), ("shatter(vec3(0.0, 9.0, 0.0))", true), ("shatter(at: vec3(0.0, 1.0, 0.15), impulse: 6000)", false)] {
        let mut game = yard(&format!("if this.tick == 3 {{ me.breaks.{call}; }}"));
        (0..3).for_each(|_| game.step());
        assert_eq!((game.text("log").as_str(), game.number("broken")), ("", 0.0), "{call}");
        assert!(is_broken(&game, "Probe"), "{call}: the physics of the same tick has it already");
        game.step();
        // It is told before the tick of the script, which counts on after it.
        assert!(game.text("log").starts_with("3 nobody, "), "{call}: {}", game.text("log"));
        assert!(game.number("broken") > 0.0, "{call}");
        if all {
            assert_eq!((game.number("broken"), game.number("broken_in")), (1.0, 4.0), "{call}");
        }
    }
    // An impact that the wall bears does nothing.
    for call in ["shatter(impulse: 1)", "shatter(impulse: 0)", "shatter(vec3(0.0, 1.0, 0.0), 1.0)"] {
        let mut game = yard(&format!("if this.tick == 3 {{ me.breaks.{call}; }}"));
        (0..30).for_each(|_| game.step());
        assert_eq!((game.text("log").as_str(), is_broken(&game, "Probe")), ("", false), "{call}");
    }
}

#[test]
fn an_explosion_breaks_and_throws_what_is_near() {
    let mut game = yard("if this.tick == 3 { physics3d.explode(vec3(0.0, 1.0, 1.0), radius: 4, impulse: 6000); }");
    (0..3).for_each(|_| game.step());
    let from = game.at("Ball");
    (0..30).for_each(|_| game.step());
    assert!(game.text("log").starts_with("3 nobody, "), "{}", game.text("log"));
    assert!(game.number("impulse") > 0.0);
    assert!(game.at("Ball").z > from.z + 1.0, "the ball flies away: {from} {}", game.at("Ball"));
    assert_eq!(game.host.take_output(), "");

    // One that is too far away, too small or no explosion at all does nothing.
    for call in ["vec3(0.0, 1.0, 9.0), 4, 6000", "vec3(0.0, 1.0, 1.0), 0, 6000", "vec3(0.0, 1.0, 1.0), 4, -1"] {
        let mut game = yard(&format!("if this.tick == 3 {{ physics3d.explode({call}); }}"));
        (0..30).for_each(|_| game.step());
        assert!(!is_broken(&game, "Probe"), "{call}");
        assert!((game.at("Ball") - from).length() < 2.0, "{call}: {}", game.at("Ball"));
    }
}

#[test]
fn what_breaks_breaks_the_same_way_after_going_back() {
    let body = "if this.tick == 5 { physics3d.explode(vec3(0.0, 1.0, 1.0), 4, 6000); } if this.tick == 9 { me.breaks.shatter(); }";
    let mut game = yard(body);
    game.host.record_history(120);
    (0..40).for_each(|_| game.step());
    let (whole, log) = (game.state(), game.text("log"));
    // Between the call and the physics there is no tick to go back to, so before it, right after it and behind both.
    for tick in [2, 4, 5, 8, 9, 20] {
        game.host.rewind_to_tick(&mut game.world, tick).unwrap();
        assert_eq!(is_broken(&game, "Probe"), tick >= 5, "in tick {tick}");
        while game.host.tick() < 40 {
            game.step();
        }
        assert_eq!(game.text("log"), log, "from tick {tick}");
        assert!(game.state() == whole, "from tick {tick} it goes another way");
    }
}

/// Every barrel explodes when it breaks, and each is in the radius of the one before it alone.
#[test]
fn barrels_of_powder_go_off_one_after_the_other() {
    let script = r#"behaviour Probe {
    var tick: int = 0;
    var gone: text = "";
    on fixed_tick(dt) { this.tick += 1; if this.tick == 3 { scene.A.breaks.shatter(); } }
}
behaviour Powder {
    func on_break(impact) {
        physics3d.explode(me.world_position, radius: 3, impulse: 60000);
        scene.Probe.probe.gone += $"{me.name}{scene.Probe.probe.tick} ";
        destroy(me);
    }
}"#;
    let barrel = |name: &str, x: f32| {
        format!("entity {name} {{ position: ({x}, 0.5, 0), Powder powder {{}}, PrototypeBlock3D block {{ size: (1, 1, 1) }}, Breakable3D breaks {{}} }}\n")
    };
    let scene = format!("{FLOOR} entity Probe {{ Probe probe {{}} }}\n{}{}{}", barrel("A", 0.0), barrel("B", 2.0), barrel("C", 4.0));
    let mut game = Game::new(script, &scene);
    ["A", "B", "C"].into_iter().for_each(|name| cut_up(&mut game, name, CRATE));
    (0..12).for_each(|_| game.step());
    // Each hears of it in the tick after it broke, before the script that counts, and its explosion is in the physics of that tick.
    assert_eq!(game.text("gone"), "A3 B4 C5 ");
    assert!(["A", "B", "C"].iter().all(|name| game.world.find(name).is_none()));
    assert_eq!(game.host.take_output(), "");
}

#[test]
fn an_explosion_ends_with_its_scene() {
    let script = r#"behaviour Probe {
    on destroy { physics3d.explode(vec3(0.0, 1.0, 1.0), 6, 9000); }
}"#;
    let scene = format!("scene 3d\n{YARD}");
    let files = Files::new(&[("scripts/Probe.hor", script), ("scenes/One.scene.hor", &scene), ("scenes/Two.scene.hor", &scene)]);
    let mut game = boot(&files, "scenes/One.scene.hor", on_the_vm);
    (0..3).for_each(|_| game.step());
    game.go(&files, "scenes/Two.scene.hor");
    cut_up(&mut game, "Probe", WALL);
    (0..10).for_each(|_| game.step());
    assert!(!is_broken(&game, "Probe"), "what the old scene asked for comes to the new one");
}
