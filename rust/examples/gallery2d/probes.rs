use super::{CheckTally, GalleryScene, SceneKind, report::TestChecks};
use horizon::{
    particles::CpuParticleSimulator,
    physics2d::*,
    pipeline2d::{RenderPipeline::*, RenderPipeline2D, Renderer2DPath::*},
    prelude::*,
    tilemap::{TileFlip, TileMap},
};

pub struct Probe {
    kind: SceneKind,
    checks: TestChecks,
    done: bool,
}
impl Probe {
    pub fn new(kind: SceneKind, _seed: u64, title: &str) -> Self {
        Self {
            kind,
            checks: TestChecks::new(title),
            done: false,
        }
    }
}
impl GalleryScene for Probe {
    fn update(&mut self, _: &mut Scene2DContext<'_>, _: f32, _: bool) {
        if self.done {
            return;
        }
        let c = &mut self.checks;
        match self.kind {
            SceneKind::CheckMap => maps(c),
            _ => unreachable!(),
        }
        c.report();
        self.done = true;
    }
    fn tally(&self) -> Option<CheckTally> {
        Some(self.checks.tally(self.done))
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let c = &self.checks;
        let _ = f.ui_canvas.text(
            &Font::ui(),
            &format!(
                "{:?}    {} / {} passed    {} failed    {} skipped",
                self.kind,
                c.passed(),
                c.count(),
                c.failed(),
                c.tally(true).skipped
            ),
            vec2(30., 110.),
            21.,
            Color::WHITE,
        );
    }
}

pub fn physics(c: &mut TestChecks) {
    let mut w = PhysicsWorld::new();
    w.set_gravity(vec2(0., -500.));
    let floor = w.create_body(BodyKind::Static, vec2(-100., -10.));
    let b = w.create_body(BodyKind::Dynamic, vec2(0., 100.));
    for (id, size) in [(floor, vec2(200., 10.)), (b, Vec2::splat(10.))] {
        c.check(
            "solid collider attached",
            w.add_collider(
                id,
                ColliderShape::rectangle(Vec2::ZERO, size),
                ColliderRole::Solid,
                "solid",
                false,
            )
            .is_some(),
        );
    }
    for _ in 0..24 {
        w.step(1. / 120.);
    }
    c.check(
        "gravity accelerates a falling body",
        w.body(b)
            .is_some_and(|b| b.velocity().y < -90. && b.position().y < 95.),
    );
    for _ in 0..216 {
        w.step(1. / 120.);
    }
    c.check(
        "the floor stops the body flush",
        w.body(b)
            .is_some_and(|b| b.position().y.abs() < 0.1 && b.velocity().y.abs() < 0.1),
    );
    if let Some(body) = w.body_mut(b) {
        body.apply_impulse(vec2(50., 200.));
    }
    for _ in 0..24 {
        w.step(1. / 120.);
    }
    c.check(
        "a thrown body moves up and across",
        w.body(b)
            .is_some_and(|b| b.position().x > 1. && b.position().y > 1.),
    );
    let rain = w.create_particle_group(128);
    let drops = w.particle_group_mut(rain).unwrap();
    drops.set_radius(2.);
    drops.set_gravity(vec2(0., -500.));
    drops.set_max_age(10.);
    drops.set_restitution(0.);
    for i in 0..20 {
        drops.add(&[ParticleState2D::new(
            vec2(-90. + i as f32 * 5., 50.),
            Vec2::ZERO,
        )]);
    }
    for _ in 0..120 {
        w.step(1. / 120.);
    }
    c.check(
        "physics particles settle above the floor",
        w.particle_group(rain).is_some_and(|g| {
            g.len() == 20
                && g.particles()
                    .iter()
                    .all(|p| p.position.y > 0. && p.position.y < 3.)
        }),
    );
    c.check(
        "a removed body is no longer queryable",
        w.remove_body(b) && w.body(b).is_none(),
    );
}
pub fn particles(c: &mut TestChecks, seed: u64) {
    let mut sim = CpuParticleSimulator::with_seed(2048, seed);
    sim.set_max_age(0.8);
    sim.set_gravity(vec2(0., -900.));
    sim.add_burst(Vec2::ZERO, 500, 300.);
    sim.update(0.15);
    c.check(
        "CPU burst comes through the spawn queue",
        sim.count() == 500,
    );

    c.check(
        "published instances follow live particles",
        sim.prepare().1.len() == 500
            && sim
                .states()
                .iter()
                .all(|p| p.position.length() > 0. && p.life < 1.),
    );
    for _ in 0..106 {
        sim.update(1. / 60.);
    }
    c.check(
        "particles expire",
        sim.count() == 0 && sim.prepare().1.is_empty(),
    );
    sim.add_burst(Vec2::ZERO, 4096, 100.);
    sim.update(0.);
    c.check("capacity clips excess spawns", sim.count() == 2048);
    // The C# grain loop is commented out. Observe the solver directly instead
    // of copying its constant zero onFloor result.
    let mut world = PhysicsWorld::new();
    let gravity = vec2(0., -900.);
    world.set_gravity(gravity);
    let ground = world.create_body(BodyKind::Static, Vec2::ZERO);
    world
        .add_collider(
            ground,
            ColliderShape::rectangle(vec2(-800., -400.), vec2(1600., 60.)),
            ColliderRole::Solid,
            "floor",
            false,
        )
        .unwrap();
    let id = world.create_particle_group(2048);
    let group = world.particle_group_mut(id).unwrap();
    group.set_radius(2.);
    group.set_restitution(0.2);
    group.set_friction(6.);
    group.set_max_age(1000.);
    group.set_gravity(gravity);
    sim.clear();
    sim.add_cone(
        vec2(400., 200.),
        -Vec2::Y,
        std::f32::consts::FRAC_PI_4,
        300,
        60.,
    );
    sim.update(0.);
    for p in sim.states() {
        group.add(&[(*p).into()]);
    }
    for _ in 0..300 {
        world.step(1. / 120.);
    }
    let grains = world.particle_group(id).unwrap().particles();
    let landed = grains
        .iter()
        .filter(|g| g.position.y > -345. && g.position.y < -300.)
        .count();
    c.check(
        &format!(
            "physics retains 300 grains and lands over 250 on floor ({} retained, {landed} landed)",
            grains.len()
        ),
        grains.len() == 300 && landed > 250,
    );
}
pub fn pipeline(c: &mut TestChecks) {
    let size = vec2(1600., 900.);
    for (name, tier, deferred, depth, scale, outer, expected) in [
        (
            "native fast forward",
            Fast,
            false,
            false,
            1.,
            true,
            DirectForward,
        ),
        ("scaled fast", Fast, false, false, 0.5, true, OffscreenFast),
        (
            "fast needs a picture",
            Fast,
            false,
            false,
            1.,
            false,
            OffscreenFast,
        ),
        (
            "depth overrides fast",
            Fast,
            false,
            true,
            1.,
            true,
            OffscreenFancy,
        ),
        (
            "fancy forward",
            Fancy,
            false,
            false,
            1.,
            true,
            OffscreenFancy,
        ),
        (
            "fancy deferred",
            Fancy,
            true,
            false,
            1.,
            true,
            DeferredFancy,
        ),
        (
            "depth overrides deferred",
            Fancy,
            true,
            true,
            1.,
            true,
            OffscreenFancy,
        ),
        (
            "performance direct",
            Performance,
            false,
            false,
            1.,
            true,
            DirectForward,
        ),
    ] {
        c.check(
            name,
            RenderPipeline2D::choose(tier, deferred, depth, size * scale, size, outer) == expected,
        );
    }
    c.check(
        "lean avoids preallocation unless depth is needed",
        !RenderPipeline2D::should_preallocate_offscreen(Fast, false)
            && RenderPipeline2D::should_preallocate_offscreen(Fast, true),
    );
}
pub fn map_source() -> horizon::content::MemorySource {
    let mut source = horizon::content::MemorySource::new();
    macro_rules! pack{($($file:literal),*)=>{$(source.insert($file,include_bytes!(concat!("../../../Horizon.Testing/Assets/examples/checks/tilemap/",$file)).to_vec()).expect("valid fixture path");)*}}
    pack!(
        "town.tmx",
        "tiles.tsx",
        "tiles.png",
        "clouds.png",
        "objects/light.tx",
        "endless.tmx",
        "slanted.tmx"
    );
    source
}
fn maps(c: &mut TestChecks) {
    let source = map_source();
    let load = |name: &str| TileMap::load_from_content(&source, name);
    c.check(
        "infinite map includes negative chunks",
        load("endless.tmx").is_ok_and(|m| (m.left, m.top, m.width, m.height) == (-16, -16, 32, 32)),
    );
    c.check(
        "unsupported projection is rejected",
        load("slanted.tmx").is_err(),
    );
    let mut m = match load("town.tmx") {
        Ok(m) => m,
        Err(e) => {
            c.check(&format!("town.tmx: {e}"), false);
            return;
        }
    };
    c.check(
        "the tileset and clouds resolve their image paths",
        ["tiles.png", "clouds.png"]
            .iter()
            .all(|file| m.image_paths().any(|p| p.ends_with(file))),
    );
    use horizon::tilemap::TileMapShape;
    c.check(
        "spawn rectangle in world units",
        m.find_object("p1").is_some_and(|o| {
            o.id == 2
                && o.class == "spawn"
                && o.shape == TileMapShape::Rectangle
                && o.position == vec2(40., 80.)
                && o.size == vec2(16., 32.)
                && o.min() == vec2(32., 64.)
        }),
    );
    c.check(
        "polygon points",
        m.find_object("zone").is_some_and(|o| {
            o.shape == TileMapShape::Polygon
                && o.position == vec2(160., 128.)
                && o.points.len() == 3
                && o.points[2] == vec2(176., 104.)
        }),
    );
    c.check(
        "text and object count",
        m.objects.len() == 7
            && m.find_object("note")
                .is_some_and(|o| o.shape == TileMapShape::Text && o.text == "a note"),
    );
    c.check(
        "light template and instance override",
        m.find_object("lamp").is_some_and(|o| {
            o.shape == TileMapShape::Point
                && o.class == "light"
                && o.position == vec2(40., 92.)
                && o.properties.get_float("light_radius", 0.) == 120.
                && o.properties.get_color("light_colour", Vec4::ZERO) == vec4(0., 0., 1., 1.)
        }),
    );
    c.check(
        "tile object rotation and inherited properties",
        m.find_object("sign").is_some_and(|o| {
            o.shape == TileMapShape::Tile
                && o.class == "sign"
                && o.rotation_degrees_ccw == -90.
                && o.tile.as_ref().is_some_and(|t| t.id == 5)
                && o.position == vec2(216., 48.)
                && o.size == Vec2::splat(32.)
                && o.properties.get_string("label", "") == "from the tile"
                && o.properties.get_bool("collidable", false)
        }),
    );
    c.check(
        "typed and missing properties",
        m.find_object("p1").is_some_and(|o| {
            o.properties.get_int("player", 0) == 1
                && o.properties.get_float("PLAYER", 0.) == 1.
                && o.properties.get_string("player", "") == "1"
                && o.properties.get_float("speed", 0.) == 2.5
                && o.properties.get_float("missing", 7.) == 7.
                && !o.properties.has("missing")
        }),
    );
    let mut left = Vec::new();
    m.dispatch_objects(|d| {
        d.of_class("SPAWN", |_| {})
            .otherwise(|o| left.push(o.name.clone()))
            .dispatch()
    });
    c.check(
        "case-insensitive dispatch leaves the other objects in file order",
        left == ["lamp", "zone", "sign", "marker", "note", "pillar"],
    );
    m.relocate(vec2(100., -50.));
    c.check(
        "move map with marker",
        m.find_object_by_id(5)
            .is_some_and(|o| o.position == vec2(108., 134.))
            && m.tile_to_world(0, 11) == vec2(108., -42.),
    );
    m.relocate(vec2(-100., 50.));
    c.check(
        "restore marker",
        m.find_object("marker")
            .is_some_and(|o| o.position == vec2(8., 184.)),
    );
    let boxes = m.build_colliders(None);
    c.check(
        "merged ground, half step and sign",
        boxes.len() == 5
            && [
                (0., 32., 128., 16.),
                (160., 32., 160., 16.),
                (0., 0., 320., 32.),
                (240., 48., 16., 8.),
                (272., 48., 16., 16.),
            ]
            .iter()
            .all(|&(x, y, w, h)| {
                boxes
                    .iter()
                    .any(|b| b.min == vec2(x, y) && b.size == vec2(w, h))
            }),
    );
    let front = m.build_colliders(Some(&|_, l| l.name == "front"));
    c.check(
        "override solid layers",
        front.len() == 1 && front[0].min == vec2(80., 64.) && front[0].size == Vec2::splat(32.),
    );
    let shadows = m.shadow_casters();
    c.check(
        "tile and pillar shadows",
        shadows.len() == 60
            && shadows.iter().filter(|v| v.y >= 48.).count() == 1
            && shadows.contains(&vec2(72., 40.))
            && shadows.contains(&vec2(72., 56.)),
    );
    c.check(
        "tile animation durations",
        m.find_layer("decor")
            .and_then(|l| l.get_tile_resolved(&m, 12, 8))
            .is_some_and(|cell| {
                let a = &cell.tile.animation;
                a.len() == 2
                    && (a[0].duration_seconds - 0.2).abs() < 0.01
                    && (a[1].duration_seconds - 0.3).abs() < 0.01
            }),
    );
    c.check(
        "town dimensions and music",
        (m.width, m.height, m.left, m.top) == (20, 12, 0, 0)
            && m.tile_size == Vec2::splat(16.)
            && m.properties.get_string("music", "") == "town",
    );
    c.check(
        "layer order including groups",
        m.layers.iter().map(|l| l.name.as_str()).eq([
            "clouds", "hills", "solid", "decor", "front", "things", "pillars",
        ]),
    );
    c.check(
        "backdrop opacity, offset and parallax",
        m.find_layer("hills").is_some_and(|l| {
            l.group == "backdrop"
                && (l.opacity - 0.25).abs() < 0.01
                && l.world_offset == vec2(8., 0.)
                && l.parallax == vec2(0.5, 1.)
        }),
    );
    c.check(
        "solid casts shadows",
        m.find_layer("solid")
            .is_some_and(|l| l.is_collidable && l.casts_shadows && !l.is_foreground),
    );
    c.check(
        "front is decoration",
        m.find_layer("front")
            .is_some_and(|l| l.is_foreground && !l.is_collidable && (l.opacity - 0.6).abs() < 0.01),
    );
    c.check(
        "tile coordinates round trip",
        (0..20).all(|x| (0..12).all(|y| m.world_to_tile(m.tile_to_world(x, y)) == (x, y))),
    );
    c.check(
        "write, flip and erase",
        m.find_layer_mut("decor").is_some_and(|l| {
            l.set_tile(3, 4, 2, TileFlip::HORIZONTAL)
                && l.get_tile_gid(3, 4) == Some((2, TileFlip::HORIZONTAL))
                && l.set_tile(3, 4, 0, TileFlip::NONE)
                && l.get_tile_gid(3, 4) == Some((0, TileFlip::NONE))
        }),
    );
}
