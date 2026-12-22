//! The dungeon: the game of the example, a [`Scene2DApp`] over a world of the engine's own components.
//!
//! The map says where things are, the scene file says what the blob is and how the dungeon behaves, and this is
//! what is left, what the things do. Nothing here reimplements the engine: the map is drawn and made solid by
//! `TileMap`, the bodies are in a `PhysicsWorld2D` stepped by `PhysicsStep2D`, the blob is a
//! `CharacterControllerComponent2D`, the pictures are `SpriteRenderer`s moved on by `SpriteAnimator`s, the camera
//! is a `Camera2DController`, the dark is a `Lighting2D` and the HUD a layout of the UI compositor.

use std::collections::HashMap;
use std::rc::Rc;

use horizon::assets2d::{SceneAssets, SceneSpec};
use horizon::camera::Camera2DController;
use horizon::components2d::{SpriteAnimator, SpriteRenderer};
use horizon::core::Rect;
use horizon::glam::{Vec2, Vec3, Vec4};
use horizon::graphics::{Canvas, Image};
use horizon::lighting::{EmissiveSource2D, Light2D, Lighting2D};
use horizon::physics2d::{
    BodyHandle, BodyKind, BodyMaterial, CharacterControllerComponent2D, ColliderRole,
    ColliderShape, ParticleState2D, PhysicsWorld2D, RadialTargets,
};
use horizon::prelude::*;
use horizon::tilemap::{TileDrawOptions, TileMap};

use super::assets;
use super::hud::Hud;
use super::scene::{DungeonRules, GameLight, Happenings, Slime, Textures, cells, place, registry};

/// How big a cell of the sprite sheet is.
const CELL: f32 = 16.0;
/// How far from the blob's middle a slime is that bites. The blob's reach is a trigger of this radius.
const BITE_REACH: f32 = 6.0;
/// How far round him the crystals he carries go, and how fast.
const ORBIT: f32 = 14.0;
const ORBIT_SPEED: f32 = 2.1;
/// How many sparks can be in the air at once.
const SPARKS: usize = 6;

type Clip = (&'static str, u32, u32, u32, f32);
const BRAZIER_CLIPS: [Clip; 2] = [("cold", 2, 1, 1, 0.15), ("burning", 3, 1, 2, 0.12)];
const GATE_CLIPS: [Clip; 1] = [("shut", 5, 1, 1, 0.15)];
const CRYSTAL_CLIPS: [Clip; 1] = [("glint", 4, 0, 4, 0.22)];
const CRATE_CLIPS: [Clip; 1] = [("crate", 6, 1, 1, 0.15)];
const SLIME_CLIPS: [Clip; 1] = [("wobble", 0, 0, 4, 0.16)];
const SPARK_CLIPS: [Clip; 1] = [("spark", 0, 1, 2, 0.06)];

/// Sorting of what is drawn, in tree order: what was spawned first is drawn first. The layers are the order the
/// spawns are made in, props, the gate, crystals, crates and slimes, the blob, then what he throws.
const EMBERS: usize = 0;
const GOO: usize = 1;
const MOTES: usize = 2;

struct Brazier {
    entity: EntityId,
    position: Vec2,
    lit: bool,
    ember_due: f32,
}

struct Crystal {
    entity: EntityId,
    colour: Vec3,
    position: Vec2,
    carried: bool,
}

struct Crate {
    body: BodyHandle,
}

struct SlimeState {
    entity: EntityId,
    body: BodyHandle,
    alive: bool,
    hop_due: f32,
}

struct Gate {
    bars: Vec<EntityId>,
    bodies: Vec<BodyHandle>,
    middle: Vec2,
    open: bool,
    gone: f32,
}

struct Spark {
    entity: EntityId,
    position: Vec2,
    velocity: Vec2,
    life: f32,
    trail_due: f32,
}

/// A light that is only there for a moment, a spark going off, a crystal picked up.
struct Flash {
    light: Light2D,
    age: f32,
    life: f32,
}

/// What the Tiled map says, read when the scene is made and turned into things when there is a world to put them in.
#[derive(Default)]
struct Spots {
    spawn: Vec2,
    crystals: Vec<(Vec2, Vec3)>,
    braziers: Vec<(Vec2, bool)>,
    slimes: Vec<Vec2>,
    crates: Vec<Vec2>,
    gate: Option<(Vec2, Vec2)>,
    exit: Option<(Vec2, Vec2)>,
    zones: Vec<(Vec2, Vec2, String)>,
}

fn read_spots(map: &TileMap) -> Spots {
    let mut spots = Spots::default();
    let Spots {
        spawn,
        crystals,
        braziers,
        slimes,
        crates,
        gate,
        exit,
        zones,
    } = &mut spots;
    map.dispatch_objects(|objects| {
        objects
            .of_class("spawn", |found| *spawn = found.position)
            .of_class("crystal", |found| {
                let colour = found.properties.get_color("colour", Vec4::ONE);
                crystals.push((found.position, colour.truncate()));
            })
            .of_class("brazier", |found| {
                braziers.push((found.position, found.properties.get_bool("lit", false)));
            })
            .of_class("slime", |found| slimes.push(found.position))
            .of_class("crate", |found| crates.push(found.position))
            .of_class("gate", |found| *gate = Some((found.min(), found.size)))
            .of_class("exit", |found| {
                *exit = Some((found.min(), found.min() + found.size));
            })
            .of_class("zone", |found| {
                zones.push((
                    found.min(),
                    found.min() + found.size,
                    found.properties.get_string("says", ""),
                ));
            })
            .dispatch();
    });
    spots
}

/// A small generator, so the dungeon does not need one more crate and a run can be told apart from the next.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32) / ((1u64 << 24) as f32)
    }
}

pub struct Dungeon {
    pub embedded: bool,
    bloom: bool,
    scope: SceneAssets,
    textures: Rc<Textures>,
    map: TileMap,
    spots: Spots,
    images: HashMap<String, Image>,
    lighting: Lighting2D,
    static_emissive: Vec<EmissiveSource2D>,
    lit: bool,
    controller: Camera2DController,
    #[cfg(not(target_arch = "wasm32"))]
    trace: bool,
    camera_ready: bool,
    hud: Option<Hud>,
    rules: DungeonRules,
    failed: Option<String>,

    hero: Option<EntityId>,
    lantern: Option<EntityId>,
    aura_added: bool,
    braziers: Vec<Brazier>,
    crystals: Vec<Crystal>,
    crates: Vec<Crate>,
    slimes: Vec<SlimeState>,
    gate: Option<Gate>,
    sparks: Vec<Spark>,
    flashes: Vec<Flash>,
    groups: [usize; 3],
    rng: Rng,

    time: f32,
    mercy: f32,
    hero_flash: f32,
    said: String,
    said_for: f32,
    spark_due: f32,
    health: i32,
    won: bool,
}

impl Dungeon {
    pub fn new() -> Result<Self, String> {
        let assets = assets::assets()?;
        let scope = SceneAssets::new(&assets, "Dungeon");
        let textures = Textures::new(scope.clone());
        let source = assets.store().source();
        let map = TileMap::load_from_content(source.as_ref(), assets::MAP)
            .map_err(|error| format!("{}: {error}", assets::MAP))?;
        // Missing tile images must fail startup, even if the scene's
        // independent sprites and HUD can still draw.
        let mut images = HashMap::new();
        for path in map.image_paths() {
            if !images.contains_key(path) {
                let image = scope
                    .image(path, horizon::graphics::Filter::Nearest)
                    .map_err(|e| format!("dungeon tile image {path}: {e}"))?;
                images.insert(path.to_owned(), image);
            }
        }
        let spots = read_spots(&map);

        let ambient = map
            .properties
            .get_color("ambient", Vec4::new(0.09, 0.1, 0.15, 1.0));
        let mut lighting = Lighting2D::new(ambient.truncate());
        lighting.y_up = true;
        lighting.lighting_pixel_size = 1.;
        lighting.ambient_occlusion.enabled = true;
        map.apply_shadow_casters_to_lighting(&mut lighting);
        let static_emissive = glowing_layers(&map);

        let mut controller = Camera2DController::new();
        controller.damping = 6.0;
        controller.world_bounds = Some(Rect::from_min_size(map.min(), map.size()));

        Ok(Self {
            embedded: false,
            bloom: true,
            scope,
            textures,
            map,
            spots,
            images,
            lighting,
            static_emissive,
            lit: true,
            controller,
            #[cfg(not(target_arch = "wasm32"))]
            trace: std::env::var_os("HORIZON_GAME_TRACE").is_some(),
            camera_ready: false,
            hud: None,
            rules: DungeonRules {
                pixel: 3.0,
                max_health: 5,
                mercy: 1.1,
                slime_sight: 105.0,
                slime_hop: 92.0,
                slime_rest: 0.85,
                spark_speed: 215.0,
                spark_life: 1.3,
                spark_every: 0.26,
                blast: 46.0,
                blast_push: 150.0,
                kindle: 24.0,
                burst: 20.0,
            },
            failed: None,
            hero: None,
            lantern: None,
            aura_added: false,
            braziers: Vec::new(),
            crystals: Vec::new(),
            crates: Vec::new(),
            slimes: Vec::new(),
            gate: None,
            sparks: Vec::new(),
            flashes: Vec::new(),
            groups: [0; 3],
            rng: Rng(0x9E37_79B9_7F4A_7C15),
            time: 0.0,
            mercy: 0.0,
            hero_flash: 0.0,
            said: String::new(),
            said_for: 0.0,
            spark_due: 0.0,
            health: 5,
            won: false,
        })
    }

    /// Builds the world: the map's solids, what the map says stands about, then the scene file, then what is thrown.
    fn build(&mut self, world: &mut World) -> Result<(), String> {
        world.resources.insert(self.scope.clone());
        world.resources.insert(Happenings::default());
        world.resources.insert(PhysicsWorld2D::new());

        let spec = self
            .scope
            .scene_spec(assets::SCENE)
            .map_err(|error| format!("{}: {error}", assets::SCENE))?;

        for name in ["floor", "decor", "lava", "walls", "glow"] {
            if !self
                .map
                .visible_layers()
                .any(|layer| layer.name == name && !layer.tiles(&self.map).is_empty())
            {
                return Err(format!(
                    "{} needs a populated visible {name} layer",
                    assets::MAP
                ));
            }
        }
        self.make_map_solid(world);
        self.make_particles(world);

        // What the map has, in the order it is drawn
        self.make_braziers(world)?;
        self.make_gate(world)?;
        self.make_crystals(world)?;
        self.make_crates(world)?;
        self.make_slimes(world)?;

        // What the scene file has: the rules, the floor, the blob and his lantern. Its entities come after the map's
        // so the blob is drawn over the crates and the slimes, the sparks over him
        self.apply_scene(world, &spec)?;
        self.make_sparks(world)?;

        self.hud = Some(Hud::load(&self.scope)?);
        self.health = self.rules.max_health;
        Ok(())
    }

    fn apply_scene(&mut self, world: &mut World, spec: &SceneSpec) -> Result<(), String> {
        let report = spec.apply(world, &registry(&self.textures));
        if !report.is_clean() {
            return Err(format!(
                "{} could not be spawned: unknown types {:?} {:?}, failures {:?}",
                assets::SCENE,
                report.unknown_entity_types,
                report.unknown_components,
                report.failures
            ));
        }
        self.rules = world
            .query::<DungeonRules>()
            .next()
            .ok_or_else(|| format!("{} is missing DungeonRules", assets::SCENE))?
            .1
            .clone();
        if world
            .query::<horizon::physics2d::PhysicsStep2D>()
            .next()
            .is_none()
        {
            return Err(format!("{} is missing the physics step", assets::SCENE));
        }
        let hero = world
            .find_by_tag("player")
            .ok_or_else(|| format!("{} has no entity tagged `player`", assets::SCENE))?;
        if world.get::<CharacterControllerComponent2D>(hero).is_none()
            || world.get::<SpriteRenderer>(hero).is_none()
            || world.get::<SpriteAnimator>(hero).is_none()
        {
            return Err(format!(
                "{} needs the player's controller, sprite and animator",
                assets::SCENE
            ));
        }
        let lantern = world
            .find("Lantern")
            .filter(|&id| world.get::<GameLight>(id).is_some())
            .ok_or_else(|| format!("{} needs a working Lantern light", assets::SCENE))?;
        place(world, hero, self.spots.spawn);
        self.hero = Some(hero);
        self.lantern = Some(lantern);
        Ok(())
    }

    fn make_map_solid(&mut self, world: &mut World) {
        let physics = world.resources.get_or_default::<PhysicsWorld2D>();
        let ground = physics.world.create_body(BodyKind::Static, Vec2::ZERO);
        for solid in self.map.build_colliders(None) {
            physics.world.add_collider(
                ground,
                ColliderShape::rectangle(solid.min, solid.size),
                ColliderRole::Solid,
                "map",
                solid.one_way,
            );
        }
    }

    /// The three kinds of particle, embers, goo and motes. They are in the physics world, so the walls and the bodies
    /// stop them: an ember that lands by a crate stays by the crate.
    fn make_particles(&mut self, world: &mut World) {
        let physics = &mut world.resources.get_or_default::<PhysicsWorld2D>().world;
        for (slot, age, friction) in [(EMBERS, 1.1, 3.0), (GOO, 1.4, 3.0), (MOTES, 1.8, 3.0)] {
            let index = physics.create_particle_group(4096);
            self.groups[slot] = index;
            if let Some(group) = physics.particle_group_mut(index) {
                group.set_radius(1.0);
                group.set_restitution(0.55);
                group.set_friction(friction);
                group.set_linear_drag(2.6);
                group.set_gravity(Vec2::ZERO);
                group.set_max_age(age);
            }
        }
    }

    /// An entity with a picture off the sheet and an animator with one clip for each of `clips`.
    fn actor(
        &self,
        world: &mut World,
        name: &str,
        position: Vec2,
        layer: i32,
        clips: &[Clip],
    ) -> Result<EntityId, String> {
        use horizon::components2d::{AnimationClip, SpriteAnimator};
        let texture = self.textures.get(assets::SPRITES)?;
        let cell = Vec2::splat(CELL);
        let first = cells(&texture, cell, clips[0].1, clips[0].2, 1)
            .into_iter()
            .next()
            .ok_or_else(|| format!("{name} has no picture"))?;
        let id = world.spawn(name);
        place(world, id, position);
        world.add(id, SpriteRenderer::new(first).layer(layer));
        let mut animator = SpriteAnimator::new();
        for &(clip, column, row, frames, frame_time) in clips {
            animator.add_clip(
                AnimationClip::new(clip, cells(&texture, cell, column, row, frames))
                    .frame_time(frame_time),
            );
        }
        world.add(id, animator);
        Ok(id)
    }

    fn make_braziers(&mut self, world: &mut World) -> Result<(), String> {
        let lit_at_start: Vec<(Vec2, bool)> = self.spots.braziers.clone();
        for (position, lit) in lit_at_start {
            let entity = self.actor(world, "Brazier", position, 0, &BRAZIER_CLIPS)?;
            // A light as well as a glow, off until it is kindled
            world.add(
                entity,
                GameLight {
                    light: Light2D {
                        color: Vec3::new(1.0, 0.72, 0.38),
                        radius: 105.0,
                        intensity: 1.0,
                        size: 4.0,
                        flicker: 0.14,
                        sprite_shadow: 0.7,
                        enabled: false,
                        ..Light2D::default()
                    },
                },
            );
            // In the way, like anything made of iron
            let physics = world.resources.get_or_default::<PhysicsWorld2D>();
            let body = physics.world.create_body(BodyKind::Static, position);
            physics.world.add_collider(
                body,
                ColliderShape::rectangle(Vec2::splat(-5.0), Vec2::splat(10.0)),
                ColliderRole::Solid,
                "brazier",
                false,
            );
            self.braziers.push(Brazier {
                entity,
                position,
                lit: false,
                ember_due: 0.0,
            });
            if lit {
                let last = self.braziers.len() - 1;
                self.kindle(world, last, true);
            }
        }
        Ok(())
    }

    fn make_gate(&mut self, world: &mut World) -> Result<(), String> {
        let Some((min, size)) = self.spots.gate else {
            return Ok(());
        };
        let count = ((size.x / CELL).round() as usize).max(1);
        let mut gate = Gate {
            bars: Vec::new(),
            bodies: Vec::new(),
            middle: min + size * 0.5,
            open: false,
            gone: 0.0,
        };
        for i in 0..count {
            let corner = min + Vec2::new(i as f32 * CELL, 0.0);
            let bar = self.actor(
                world,
                "Gate",
                corner + Vec2::splat(CELL * 0.5),
                1,
                &GATE_CLIPS,
            )?;
            // It blocks light as well as him. What is behind it is the brightest thing in the dungeon
            if let Some(sprite) = world.get_mut::<SpriteRenderer>(bar) {
                sprite.casts_shadows = true;
            }
            let physics = world.resources.get_or_default::<PhysicsWorld2D>();
            let body = physics.world.create_body(BodyKind::Static, corner);
            physics.world.add_collider(
                body,
                ColliderShape::rectangle(Vec2::ZERO, Vec2::splat(CELL)),
                ColliderRole::Solid,
                "gate",
                false,
            );
            gate.bars.push(bar);
            gate.bodies.push(body);
        }
        self.gate = Some(gate);
        Ok(())
    }

    fn make_crystals(&mut self, world: &mut World) -> Result<(), String> {
        let spots = self.spots.crystals.clone();
        for (position, colour) in spots {
            let entity = self.actor(world, "Crystal", position, 2, &CRYSTAL_CLIPS)?;
            // The stone is white, the colour is its own, and it gives off most of it
            if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
                sprite.tint = Color::rgb(colour.x, colour.y, colour.z);
                sprite.flash_color = Color::rgb(colour.x, colour.y, colour.z);
                sprite.flash_amount = 0.8;
            }
            self.crystals.push(Crystal {
                entity,
                colour,
                position,
                carried: false,
            });
        }
        Ok(())
    }

    /// Crates: bodies heavier than he is and with the floor dragging at them, there to be leant on.
    fn make_crates(&mut self, world: &mut World) -> Result<(), String> {
        let spots = self.spots.crates.clone();
        for position in spots {
            let entity = self.actor(world, "Crate", position, 2, &CRATE_CLIPS)?;
            // A box in the way of a lamp throws a shadow, and the shadow goes where the box is pushed
            if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
                sprite.casts_shadows = true;
            }
            let physics = world.resources.get_or_default::<PhysicsWorld2D>();
            let body = physics.world.create_body(BodyKind::Dynamic, position);
            physics.world.add_collider(
                body,
                ColliderShape::rectangle(Vec2::splat(-7.0), Vec2::splat(14.0)),
                ColliderRole::Solid,
                "crate",
                false,
            );
            if let Some(b) = physics.world.body_mut(body) {
                b.set_mass(2.5);
                b.set_material(BodyMaterial {
                    restitution: 0.0,
                    friction: 0.0,
                    linear_drag: 9.0,
                });
                b.set_stops_flush(true);
            }
            physics.link_body(body, entity);
            self.crates.push(Crate { body });
        }
        Ok(())
    }

    /// Slimes: bodies that get about by kicking themselves off, at him when they can see him.
    fn make_slimes(&mut self, world: &mut World) -> Result<(), String> {
        let spots = self.spots.slimes.clone();
        for position in spots {
            let entity = self.actor(world, "Slime", position, 2, &SLIME_CLIPS)?;
            if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
                sprite.casts_shadows = true;
                sprite.offset = Vec2::new(0.0, 3.0);
                // Faintly, and green. A slime coming up a dark passage is seen by what it lights before it is seen
                sprite.flash_color = Color::rgb(0.45, 1.0, 0.55);
                sprite.flash_amount = 0.32;
            }
            world.add(entity, Slime);
            let hop_due = self.rng.next() * self.rules.slime_rest;
            let physics = world.resources.get_or_default::<PhysicsWorld2D>();
            let body = physics.world.create_body(BodyKind::Dynamic, position);
            physics.world.add_collider(
                body,
                ColliderShape::rectangle(Vec2::new(-5.0, -4.0), Vec2::new(10.0, 8.0)),
                ColliderRole::Solid,
                "slime",
                false,
            );
            if let Some(b) = physics.world.body_mut(body) {
                b.set_material(BodyMaterial {
                    restitution: 0.3,
                    friction: 0.0,
                    linear_drag: 3.5,
                });
                b.set_stops_flush(true);
            }
            physics.link_body(body, entity);
            self.slimes.push(SlimeState {
                entity,
                body,
                alive: true,
                hop_due,
            });
        }
        Ok(())
    }

    /// The sparks there can be, put away until they are thrown.
    fn make_sparks(&mut self, world: &mut World) -> Result<(), String> {
        for _ in 0..SPARKS {
            let entity = self.actor(world, "Spark", Vec2::ZERO, 4, &SPARK_CLIPS)?;
            if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
                sprite.visible = false;
                sprite.flash_color = Color::rgb(1.0, 0.82, 0.45);
                sprite.flash_amount = 1.0;
            }
            world.add(
                entity,
                GameLight {
                    light: Light2D {
                        color: Vec3::new(1.0, 0.75, 0.4),
                        radius: 62.0,
                        intensity: 0.9,
                        size: 2.0,
                        enabled: false,
                        ..Light2D::default()
                    },
                },
            );
            self.sparks.push(Spark {
                entity,
                position: Vec2::ZERO,
                velocity: Vec2::ZERO,
                life: 0.0,
                trail_due: 0.0,
            });
        }
        Ok(())
    }

    // ------------------------------------------------------------------------------------------------------------
    // What the world says about the blob

    fn hero_body(&self, world: &World) -> Option<BodyHandle> {
        world
            .get::<CharacterControllerComponent2D>(self.hero?)?
            .controller()
            .map(|controller| controller.body)
    }

    /// Where the blob is, as the physics has him, the middle of his box.
    fn hero_position(&self, world: &World) -> Option<Vec2> {
        let body = self.hero_body(world)?;
        let physics = world.resources.get::<PhysicsWorld2D>()?;
        Some(physics.world.body(body)?.position())
    }

    fn hero_velocity(&self, world: &World) -> Vec2 {
        self.hero_body(world)
            .and_then(|body| {
                let physics = world.resources.get::<PhysicsWorld2D>()?;
                Some(physics.world.body(body)?.velocity())
            })
            .unwrap_or(Vec2::ZERO)
    }

    fn say(&mut self, what: &str, seconds: f32) {
        what.clone_into(&mut self.said);
        self.said_for = seconds;
    }

    fn flash(&mut self, light: Light2D, seconds: f32) {
        self.flashes.push(Flash {
            light,
            age: 0.0,
            life: seconds,
        });
    }

    /// Throws `count` particles of a kind from `at`, any way round, up to `speed`.
    fn burst(&mut self, world: &mut World, kind: usize, at: Vec2, count: usize, speed: f32) {
        let mut made = Vec::with_capacity(count);
        for _ in 0..count {
            let angle = self.rng.next() * std::f32::consts::TAU;
            let how_fast = speed * (0.35 + 0.65 * self.rng.next());
            made.push(ParticleState2D::new(
                at,
                Vec2::new(angle.cos(), angle.sin()) * how_fast,
            ));
        }
        self.add_particles(world, kind, &made);
    }

    /// Throws `count` particles of a kind from `at`, towards `direction` give or take `spread` (a fraction of a turn).
    fn cone(
        &mut self,
        world: &mut World,
        kind: usize,
        at: Vec2,
        direction: Vec2,
        spread: f32,
        count: usize,
        speed: f32,
    ) {
        let base = direction.y.atan2(direction.x);
        let mut made = Vec::with_capacity(count);
        for _ in 0..count {
            let angle = base + (self.rng.next() - 0.5) * spread * std::f32::consts::TAU;
            let how_fast = speed * (0.5 + 0.5 * self.rng.next());
            made.push(ParticleState2D::new(
                at,
                Vec2::new(angle.cos(), angle.sin()) * how_fast,
            ));
        }
        self.add_particles(world, kind, &made);
    }

    fn add_particles(&self, world: &mut World, kind: usize, made: &[ParticleState2D]) {
        if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>()
            && let Some(group) = physics.world.particle_group_mut(self.groups[kind])
        {
            group.add(made);
        }
    }

    // ------------------------------------------------------------------------------------------------------------
    // Braziers, the gate and the crystals

    fn kindle(&mut self, world: &mut World, index: usize, quietly: bool) {
        let brazier = &mut self.braziers[index];
        if brazier.lit {
            return;
        }
        brazier.lit = true;
        let (entity, position) = (brazier.entity, brazier.position);
        if let Some(light) = world.get_mut::<GameLight>(entity) {
            light.light.enabled = true;
        }
        if let Some(animator) = world.get_mut::<SpriteAnimator>(entity) {
            animator.play("burning", true);
        }
        if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
            sprite.flash_color = Color::rgb(1.0, 0.8, 0.45);
            sprite.flash_amount = 0.85;
        }
        if !quietly {
            self.burst(world, EMBERS, position, 26, 55.0);
        }
    }

    fn tend_braziers(&mut self, world: &mut World, dt: f32) {
        for index in 0..self.braziers.len() {
            let brazier = &mut self.braziers[index];
            if !brazier.lit {
                continue;
            }
            brazier.ember_due -= dt;
            if brazier.ember_due > 0.0 {
                continue;
            }
            brazier.ember_due = 0.12 + self.rng.next() * 0.3;
            let position = brazier.position;
            let angle = self.rng.next() * std::f32::consts::TAU;
            self.cone(
                world,
                EMBERS,
                position,
                Vec2::new(angle.cos(), angle.sin()),
                0.6,
                1,
                22.0,
            );
        }
    }

    fn lit_count(&self) -> usize {
        self.braziers.iter().filter(|b| b.lit).count()
    }

    fn carried_count(&self) -> usize {
        self.crystals.iter().filter(|c| c.carried).count()
    }

    /// A crystal is picked up when he walks into it, and the ones he has go round and round him. They go on glowing,
    /// so the more he has found the more of a lamp he is.
    fn carry_crystals(&mut self, world: &mut World, dt: f32, middle: Vec2) {
        let mut carried = 0;
        for index in 0..self.crystals.len() {
            let crystal = &mut self.crystals[index];
            if !crystal.carried {
                // Bobbing where it lies, so it reads as something to be had
                let bob = Vec2::new(0.0, (self.time * 3.0 + index as f32).sin() * 1.5);
                let (entity, position, colour) = (crystal.entity, crystal.position, crystal.colour);
                place(world, entity, position + bob);
                if middle.distance(position) > 11.0 {
                    continue;
                }
                self.crystals[index].carried = true;
                self.burst(world, MOTES, position, 50, 70.0);
                self.flash(
                    Light2D {
                        position,
                        radius: 150.0,
                        intensity: 2.0,
                        color: colour,
                        ..Light2D::default()
                    },
                    0.5,
                );
                let all = self.carried_count() == self.crystals.len();
                self.say(
                    if all {
                        "that is all three, the gate is north of the hall"
                    } else {
                        "a crystal, and it goes on glowing"
                    },
                    3.5,
                );
            }
            // A third of the way round from the last one, and after it smoothly, not snapped into place
            let angle = self.time * ORBIT_SPEED + carried as f32 * std::f32::consts::TAU / 3.0;
            carried += 1;
            let wanted = middle + Vec2::new(angle.cos(), angle.sin() * 0.7) * ORBIT;
            let crystal = &mut self.crystals[index];
            crystal.position = crystal.position.lerp(wanted, 1.0 - (-9.0 * dt).exp());
            let (entity, position) = (crystal.entity, crystal.position);
            place(world, entity, position);
        }
    }

    /// The gate opens once he stands in front of it with all of them, and he has won when he gets out.
    fn watch_the_gate(&mut self, world: &mut World, dt: f32, at: Vec2) {
        let all = !self.crystals.is_empty() && self.carried_count() == self.crystals.len();
        if let Some(gate) = &mut self.gate {
            if !gate.open {
                if all && at.distance(gate.middle) < 40.0 {
                    gate.open = true;
                    gate.gone = 0.9;
                    let middle = gate.middle;
                    // Out of the world, the map is counted again and he can walk through
                    let bodies = std::mem::take(&mut gate.bodies);
                    if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>() {
                        for body in bodies {
                            physics.world.remove_body(body);
                        }
                    }
                    self.burst(world, MOTES, middle, 90, 80.0);
                    self.flash(
                        Light2D {
                            position: middle,
                            radius: 190.0,
                            intensity: 2.4,
                            color: Vec3::new(0.7, 0.9, 1.0),
                            ..Light2D::default()
                        },
                        0.7,
                    );
                    self.say("the gate lets go", 3.0);
                }
            } else if gate.gone > 0.0 {
                gate.gone -= dt;
                // The bars fade, and as they do they stop blocking the light of the pool behind them
                let fade = (gate.gone / 0.9).clamp(0.0, 1.0);
                for &bar in &gate.bars {
                    if let Some(sprite) = world.get_mut::<SpriteRenderer>(bar) {
                        sprite.tint = Color::rgba(1.0, 1.0, 1.0, fade * fade);
                        sprite.shadow_opacity = fade * fade;
                        if gate.gone <= 0.0 {
                            sprite.visible = false;
                            sprite.casts_shadows = false;
                        }
                    }
                }
            }
        }

        if !self.won
            && let Some((min, max)) = self.spots.exit
            && at.x >= min.x
            && at.x <= max.x
            && at.y >= min.y
            && at.y <= max.y
        {
            self.won = true;
            if let Some(hud) = &mut self.hud {
                hud.set_banner("OUT OF THE DARK");
            }
            self.burst(world, MOTES, at, 160, 120.0);
            self.say("that is all of it, esc is the way back out", 60.0);
        }
    }

    // ------------------------------------------------------------------------------------------------------------
    // Slimes and sparks

    fn move_slimes(&mut self, world: &mut World, dt: f32, hero: Vec2) {
        for index in 0..self.slimes.len() {
            let slime = &mut self.slimes[index];
            if !slime.alive {
                continue;
            }
            slime.hop_due -= dt;
            if slime.hop_due > 0.0 {
                continue;
            }
            let body = slime.body;
            let entity = slime.entity;
            let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>() else {
                return;
            };
            let Some(at) = physics.world.body(body).map(|b| b.position()) else {
                continue;
            };
            let to = hero - at;
            let distance = to.length();
            let way = if distance < self.rules.slime_sight && distance > 0.01 && !self.won {
                to / distance
            } else {
                let angle = self.rng.next() * std::f32::consts::TAU;
                Vec2::new(angle.cos(), angle.sin()) * 0.5
            };
            // A kick is an impulse to its body and that is all the moving there is, the world does the rest,
            // walls, crates and each other included
            if let Some(b) = physics.world.body_mut(body) {
                let mass = b.mass();
                b.apply_impulse(way * (self.rules.slime_hop * mass));
            }
            self.slimes[index].hop_due = self.rules.slime_rest * (0.8 + self.rng.next() * 0.5);
            if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
                sprite.flip_x = way.x < 0.0;
            }
        }
    }

    fn burst_slime(&mut self, world: &mut World, index: usize) {
        let slime = &mut self.slimes[index];
        slime.alive = false;
        let (entity, body) = (slime.entity, slime.body);
        let mut at = Vec2::ZERO;
        if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>() {
            at = physics
                .world
                .body(body)
                .map_or(Vec2::ZERO, |b| b.position());
            physics.unlink_body(body);
            physics.world.remove_body(body);
        }
        world.destroy(entity);
        self.burst(world, GOO, at, 70, 95.0);
        self.flash(
            Light2D {
                position: at,
                radius: 120.0,
                intensity: 1.6,
                color: Vec3::new(0.45, 1.0, 0.55),
                ..Light2D::default()
            },
            0.4,
        );
    }

    /// Throws a spark a way, if there is one to be had and the last one was a moment ago.
    fn throw(&mut self, world: &mut World, way: Vec2, from: Vec2, carried: Vec2) {
        if self.spark_due > 0.0 || self.won || way.length_squared() < 0.0001 {
            return;
        }
        let way = way.normalize();
        for index in 0..self.sparks.len() {
            if self.sparks[index].life > 0.0 {
                continue;
            }
            let spark = &mut self.sparks[index];
            spark.position = from + way * 8.0;
            spark.velocity = way * self.rules.spark_speed + carried * 0.35;
            spark.life = self.rules.spark_life;
            let entity = spark.entity;
            if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
                sprite.visible = true;
            }
            if let Some(light) = world.get_mut::<GameLight>(entity) {
                light.light.enabled = true;
            }
            self.spark_due = self.rules.spark_every;
            return;
        }
    }

    /// A spark is not a body, it goes in a straight line and is asked every tick whether it is in the map yet
    /// (`PhysicsWorld::overlaps_static`) or near enough to a slime or a crate, and goes off when it is.
    fn move_sparks(&mut self, world: &mut World, dt: f32) {
        let probe = ColliderShape::rectangle(Vec2::splat(-2.0), Vec2::splat(4.0));
        for index in 0..self.sparks.len() {
            if self.sparks[index].life <= 0.0 {
                continue;
            }
            let spark = &mut self.sparks[index];
            spark.life -= dt;
            spark.position += spark.velocity * dt;
            spark.trail_due -= dt;
            let (entity, position, velocity, life) =
                (spark.entity, spark.position, spark.velocity, spark.life);
            place(world, entity, position);

            // A few embers shed on the way, they light the floor behind it for a moment
            if self.sparks[index].trail_due <= 0.0 {
                self.sparks[index].trail_due = 0.03;
                let behind = -velocity.normalize_or_zero();
                self.cone(world, EMBERS, position, behind, 0.9, 1, 30.0);
            }

            let in_the_map = world
                .resources
                .get::<PhysicsWorld2D>()
                .is_some_and(|physics| physics.world.overlaps_static(&probe, position));
            if life <= 0.0 || in_the_map || self.hits_somebody(world, position) {
                self.go_off(world, index);
            }
        }
    }

    fn hits_somebody(&self, world: &World, at: Vec2) -> bool {
        let Some(physics) = world.resources.get::<PhysicsWorld2D>() else {
            return false;
        };
        let slime_hit = self.slimes.iter().filter(|s| s.alive).any(|s| {
            physics
                .world
                .body(s.body)
                .is_some_and(|b| b.position().distance_squared(at) < 8.0 * 8.0)
        });
        slime_hit
            || self.crates.iter().any(|c| {
                physics.world.body(c.body).is_some_and(|b| {
                    let off = (b.position() - at).abs();
                    off.x < 9.0 && off.y < 9.0
                })
            })
    }

    /// A spark going off: a flash, a burst of embers and a shove to everything round it that is a body or a particle,
    /// which is one call to the world. The crates slide off, the slimes too far to burst are knocked back, the
    /// embers that were lying about are blown away. Then whatever was right next to it, a brazier catches and a
    /// slime does not get up again.
    fn go_off(&mut self, world: &mut World, index: usize) {
        let spark = &mut self.sparks[index];
        spark.life = 0.0;
        let (entity, at) = (spark.entity, spark.position);
        if let Some(sprite) = world.get_mut::<SpriteRenderer>(entity) {
            sprite.visible = false;
        }
        if let Some(light) = world.get_mut::<GameLight>(entity) {
            light.light.enabled = false;
        }
        self.flash(
            Light2D {
                position: at,
                radius: 150.0,
                intensity: 2.2,
                color: Vec3::new(1.0, 0.8, 0.5),
                glow: 0.3,
                ..Light2D::default()
            },
            0.35,
        );
        self.burst(world, EMBERS, at, 46, 85.0);

        // Him excepted, it is his spark
        let except = self.hero_body(world);
        if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>() {
            physics.world.apply_radial_impulse(
                at,
                self.rules.blast,
                self.rules.blast_push,
                RadialTargets::All,
                except,
            );
        }

        for brazier in 0..self.braziers.len() {
            let near = self.braziers[brazier].position.distance_squared(at)
                < self.rules.kindle * self.rules.kindle;
            if near && !self.braziers[brazier].lit {
                self.kindle(world, brazier, false);
                let everything = self.lit_count() == self.braziers.len();
                self.say(
                    if everything {
                        "every brazier is burning, there is no dark left to be in"
                    } else {
                        "a brazier catches"
                    },
                    2.5,
                );
            }
        }

        for slime in 0..self.slimes.len() {
            if !self.slimes[slime].alive {
                continue;
            }
            let body = self.slimes[slime].body;
            let close = world
                .resources
                .get::<PhysicsWorld2D>()
                .and_then(|physics| physics.world.body(body))
                .is_some_and(|b| {
                    b.position().distance_squared(at) < self.rules.burst * self.rules.burst
                });
            if close {
                self.burst_slime(world, slime);
            }
        }
    }

    // ------------------------------------------------------------------------------------------------------------
    // The blob

    /// He is bitten. He is knocked off the way he was bitten from, which is a shove like any other to the body, and
    /// left alone for a moment. Bitten enough he wakes up where he started with what he had found, this is an
    /// example and not a punishment.
    fn hurt(&mut self, world: &mut World, from: Vec2) {
        if self.mercy > 0.0 || self.won {
            return;
        }
        self.mercy = self.rules.mercy;
        self.health -= 1;
        self.hero_flash = 0.45;
        let (Some(body), Some(here)) = (self.hero_body(world), self.hero_position(world)) else {
            return;
        };
        let away = here - from;
        let way = if away.length_squared() > 0.01 {
            away.normalize()
        } else {
            Vec2::Y
        };
        if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>()
            && let Some(b) = physics.world.body_mut(body)
        {
            b.set_velocity(b.velocity() + way * 150.0);
        }
        self.burst(world, GOO, here, 14, 60.0);

        if self.health > 0 {
            return;
        }
        self.health = self.rules.max_health;
        if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>()
            && let Some(b) = physics.world.body_mut(body)
        {
            b.set_position(self.spots.spawn);
            b.set_velocity(Vec2::ZERO);
        }
        if let Some(hero) = self.hero {
            place(world, hero, self.spots.spawn);
        }
        self.camera_ready = false;
        self.say("the dark got him, and here he is again", 4.0);
    }

    /// The reach of a bite, a trigger on his body. A slime that gets into it hears the physics say so.
    fn give_him_reach(&mut self, world: &mut World) {
        if self.aura_added {
            return;
        }
        let Some(body) = self.hero_body(world) else {
            return;
        };
        if let Some(physics) = world.resources.get_mut::<PhysicsWorld2D>() {
            physics.world.add_collider(
                body,
                ColliderShape::circle(Vec2::ZERO, BITE_REACH),
                ColliderRole::Sensor,
                "bite",
                false,
            );
            self.aura_added = true;
        }
    }

    fn show_hero(&mut self, world: &mut World, dt: f32, moving: bool) {
        let Some(hero) = self.hero else {
            return;
        };
        let facing = world
            .get::<CharacterControllerComponent2D>(hero)
            .map_or(Vec2::X, CharacterControllerComponent2D::facing);
        self.hero_flash = (self.hero_flash - dt).max(0.0);
        let see_through = self.mercy > 0.0 && (self.time * 14.0) as i32 % 2 == 0;
        if let Some(sprite) = world.get_mut::<SpriteRenderer>(hero) {
            if facing.x.abs() > 0.3 {
                sprite.flip_x = facing.x < 0.0;
            }
            // See through while nothing can bite him, which is how everybody knows it
            sprite.tint = Color::rgba(1.0, 1.0, 1.0, if see_through { 0.45 } else { 1.0 });
            sprite.flash_color = Color::rgb(1.0, 0.3, 0.3);
            sprite.flash_amount = self.hero_flash / 0.45 * 0.7;
        }
        if let Some(animator) = world.get_mut::<SpriteAnimator>(hero) {
            animator.play(if moving { "hop" } else { "idle" }, false);
        }
    }

    // ------------------------------------------------------------------------------------------------------------
    // The light

    /// Gathers what shines this frame into the frame's lighting: every light that is an entity, the flashes, and
    /// what glows, which the lighting lights the floor round.
    fn gather_light(&mut self, world: &World) {
        self.lighting.time = self.time;
        self.lighting.lights.clear();
        self.lighting.emissive.clear();
        self.lighting
            .emissive
            .extend_from_slice(&self.static_emissive);

        for (id, light) in world.query::<GameLight>() {
            if !light.light.enabled {
                continue;
            }
            let mut found = light.light;
            if let Some(at) = world.world_position(id) {
                found.position = at;
            }
            self.lighting.lights.push(found);
        }
        for flash in &self.flashes {
            let mut light = flash.light;
            light.intensity *= (1.0 - flash.age / flash.life).clamp(0.0, 1.0);
            self.lighting.lights.push(light);
        }

        for brazier in self.braziers.iter().filter(|b| b.lit) {
            self.lighting.emissive.push(EmissiveSource2D::point(
                brazier.position,
                Vec3::new(1.0, 0.8, 0.45),
                40.0,
                0.8,
            ));
        }
        for crystal in &self.crystals {
            self.lighting.emissive.push(EmissiveSource2D::point(
                crystal.position,
                crystal.colour,
                36.0,
                0.7,
            ));
        }
        if let Some(physics) = world.resources.get::<PhysicsWorld2D>() {
            for slime in self.slimes.iter().filter(|s| s.alive) {
                if let Some(body) = physics.world.body(slime.body) {
                    self.lighting.emissive.push(EmissiveSource2D::point(
                        body.position(),
                        Vec3::new(0.45, 1.0, 0.55),
                        22.0,
                        0.25,
                    ));
                }
            }
        }
        for spark in self.sparks.iter().filter(|s| s.life > 0.0) {
            self.lighting.emissive.push(EmissiveSource2D::point(
                spark.position,
                Vec3::new(1.0, 0.82, 0.45),
                30.0,
                1.0,
            ));
        }
    }

    fn draw_particles(&self, canvas: &mut Canvas, world: &World) {
        let Some(physics) = world.resources.get::<PhysicsWorld2D>() else {
            return;
        };
        const LOOKS: [(usize, Vec3, Vec3); 3] = [
            (
                EMBERS,
                Vec3::new(1.0, 0.78, 0.3),
                Vec3::new(0.7, 0.12, 0.02),
            ),
            (GOO, Vec3::new(0.55, 1.0, 0.6), Vec3::new(0.05, 0.4, 0.15)),
            (MOTES, Vec3::new(0.85, 0.95, 1.0), Vec3::new(0.2, 0.45, 0.9)),
        ];
        for (kind, from, to) in LOOKS {
            let Some(group) = physics.world.particle_group(self.groups[kind]) else {
                continue;
            };
            for particle in group.particles() {
                let age = 1.0 - particle.life.clamp(0.0, 1.0);
                let colour = from.lerp(to, age);
                canvas.circle(
                    particle.position,
                    0.75,
                    Color::rgba(colour.x, colour.y, colour.z, particle.life.clamp(0.0, 1.0)),
                );
            }
        }
    }
}

/// The emissive layers of the map as lights: a run of tiles in a row is one rectangle that shines. What a layer
/// shines with is told by its name, a map says which layers glow and a game says what colour lava is.
fn glowing_layers(map: &TileMap) -> Vec<EmissiveSource2D> {
    let mut out = Vec::new();
    let tile = map.tile_size;
    for layer in map.layers.iter().filter(|l| l.visible && l.emissive > 0.0) {
        let (colour, radius, intensity) = if layer.name.eq_ignore_ascii_case("lava") {
            (Vec3::new(1.0, 0.32, 0.1), 44.0, 0.9)
        } else {
            (Vec3::new(0.45, 0.9, 0.7), 30.0, 0.6)
        };
        let mut run: Option<(i32, i32, Vec2)> = None; // row, last column, where the run starts
        let flush =
            |run: &mut Option<(i32, i32, Vec2)>, out: &mut Vec<EmissiveSource2D>, columns: i32| {
                if let Some((_, _, start)) = run.take() {
                    let min = start - tile * 0.5;
                    let rect = Rect::from_min_size(min, Vec2::new(columns as f32 * tile.x, tile.y));
                    out.push(EmissiveSource2D::rect(
                        rect,
                        colour,
                        radius,
                        intensity * layer.emissive,
                    ));
                }
            };
        let mut columns = 0;
        for cell in layer.tiles(map) {
            match run {
                Some((row, last, _)) if row == cell.y && last + 1 == cell.x => {
                    run = run.map(|(row, _, start)| (row, cell.x, start));
                    columns += 1;
                }
                _ => {
                    flush(&mut run, &mut out, columns);
                    run = Some((cell.y, cell.x, cell.center));
                    columns = 1;
                }
            }
        }
        flush(&mut run, &mut out, columns);
    }
    out
}

impl Scene2DApp for Dungeon {
    fn init(&mut self, ctx: &mut Scene2DContext<'_>) {
        if let Err(problem) = self.build(ctx.world) {
            eprintln!("gameplay2d: {problem}");
            self.failed = Some(problem);
        }
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        if ctx.input.pressed(Key::Escape) {
            if self.embedded {
                ctx.commands.pop();
            } else {
                ctx.commands.close();
            }
            return;
        }
        if self.failed.is_some() {
            return;
        }
        ctx.request_redraw();

        self.time += dt;
        self.mercy = (self.mercy - dt).max(0.0);
        self.spark_due = (self.spark_due - dt).max(0.0);
        self.said_for -= dt;
        self.map.update(dt);
        for flash in &mut self.flashes {
            flash.age += dt;
        }
        self.flashes.retain(|flash| flash.age < flash.life);

        self.give_him_reach(ctx.world);
        let (Some(hero), Some(here)) = (self.hero, self.hero_position(ctx.world)) else {
            return;
        };
        let velocity = self.hero_velocity(ctx.world);

        // The keys
        let input = ctx.input;
        if input.pressed(Key::V) {
            self.bloom = !self.bloom;
        }
        if input.pressed(Key::F) {
            self.lit = !self.lit;
        }
        if input.pressed(Key::L)
            && let Some(lantern) = self.lantern
            && let Some(light) = ctx.world.get_mut::<GameLight>(lantern)
        {
            light.light.enabled = !light.light.enabled;
        }

        // Which way he is being steered, from whatever is being held. The controller makes a walk of it
        use horizon::input::GamepadInput as Pad;
        let pad = input.gamepads.first();
        let stick = pad.map_or(Vec2::ZERO, |p| {
            let held = |b| p.is_down(b) as u8 as f32;
            p.state.left_stick
                + Vec2::new(
                    held(Pad::DPadRight) - held(Pad::DPadLeft),
                    held(Pad::DPadUp) - held(Pad::DPadDown),
                )
        });
        let steer = (stick
            + input.direction(Key::A, Key::D, Key::S, Key::W)
            + input.direction(Key::Left, Key::Right, Key::Down, Key::Up))
        .clamp_length_max(1.0);
        if let Some(controller) = ctx.world.get_mut::<CharacterControllerComponent2D>(hero) {
            controller.move_input = steer;
        }

        // A click throws it at the pointer, a key throws it the way he is facing
        let facing = ctx
            .world
            .get::<CharacterControllerComponent2D>(hero)
            .map_or(Vec2::X, CharacterControllerComponent2D::facing);
        if input.button(MouseButton::Left).pressed {
            let aim = ctx.screen_to_world(input.mouse) - here;
            self.throw(ctx.world, aim, here, velocity);
        } else if input.pressed(Key::Space)
            || pad.is_some_and(|p| p.was_pressed(Pad::A) || p.was_pressed(Pad::X))
        {
            self.throw(ctx.world, facing, here, velocity);
        }

        // What the physics said happened since the last frame: slimes that got into his reach
        let bites = ctx
            .world
            .resources
            .get_mut::<Happenings>()
            .map(|happened| std::mem::take(&mut happened.bites))
            .unwrap_or_default();
        for slime in bites {
            self.hurt(ctx.world, slime);
        }

        self.show_hero(ctx.world, dt, velocity.length_squared() > 36.0);
        self.move_sparks(ctx.world, dt);
        self.move_slimes(ctx.world, dt, here);
        self.carry_crystals(ctx.world, dt, here);
        self.tend_braziers(ctx.world, dt);
        self.watch_the_gate(ctx.world, dt, here);

        // The camera goes after him, smoothly, and never looks past the edge of the map
        ctx.camera.zoom = 1.0 / self.rules.pixel;
        if self.camera_ready {
            self.controller.update(ctx.camera, Some(here), dt);
        } else {
            self.controller.snap_to(ctx.camera, here);
            self.camera_ready = true;
        }

        #[cfg(not(target_arch = "wasm32"))]
        if self.trace
            && ((ctx.runtime * 4.).fract() < dt as f64 * 4.
                || input
                    .events()
                    .iter()
                    .any(|e| matches!(e.event, InputEvent::Key { .. } | InputEvent::Focus(_))))
        {
            for edge in input.events() {
                if matches!(edge.event, InputEvent::Key { .. } | InputEvent::Focus(_)) {
                    eprintln!(
                        "[Event] runtime={:.4} timestamp={:.4} dt={:.5} {:?}",
                        ctx.runtime, edge.time, dt, edge.event
                    );
                }
            }
            let camera = ctx.camera.shown_position();
            let lamp = self
                .lantern
                .and_then(|id| ctx.world.get::<GameLight>(id))
                .is_some_and(|l| l.light.enabled);
            eprintln!(
                "[Dungeon] {:.3} {} {} {} {} {} {} {} {} {} {} {} {}",
                ctx.runtime,
                here.x,
                here.y,
                velocity.x,
                velocity.y,
                camera.x,
                camera.y,
                ctx.camera.zoom,
                lamp,
                self.lit,
                self.sparks.iter().filter(|s| s.life > 0.).count(),
                steer.x,
                steer.y
            );
        }
        self.update_hud(ctx, here, dt);
    }

    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        let mut presentation = horizon::presentation::Presentation2D::fancy();
        if self.bloom {
            presentation = presentation.with_bloom(0.75, 0.35, 2);
        }
        frame.presentation = presentation;
        frame.clear_color = self
            .map
            .background_color
            .map_or(Color::rgba(0.01, 0.01, 0.02, 1.0), |c| {
                Color::rgba(c.x, c.y, c.z, c.w)
            });
        if self.failed.is_some() {
            return;
        }
        let view = ctx.camera.bounds();

        // The map, by what it says about itself, the lava and the glow layers drawn bright
        let mut resolve = |path: &str| self.images.get(path).cloned();
        let options = TileDrawOptions::default()
            .with_view(view)
            .with_camera_center(ctx.camera.shown_position());
        self.map
            .draw_to_canvas(&mut frame.canvas, &mut resolve, options);

        // Then what stands about and who walks about, lit by what shines in the dark
        if self.lit {
            self.gather_light(ctx.world);
            frame.lighting = Some((self.lighting.clone(), view));
        }
        ctx.draw_world(frame);
        self.draw_particles(&mut frame.canvas, ctx.world);
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        if let Some(problem) = &self.failed {
            let font = Font::ui();
            frame.ui_canvas.text(
                &font,
                problem,
                Vec2::new(24.0, 24.0),
                18.0,
                Color::rgb(1.0, 0.5, 0.5),
            );
            return;
        }
        if let Some(hud) = &mut self.hud {
            frame.draw_compositor(&mut hud.compositor);
        }
    }
}

impl Dungeon {
    /// The HUD, kept up to date. What was said lately wins over what the room he is in has to say.
    fn update_hud(&mut self, ctx: &mut Scene2DContext<'_>, here: Vec2, dt: f32) {
        let carried = self.carried_count();
        let found = format!(
            "crystals {carried} of {}    braziers {} of {}",
            self.crystals.len(),
            self.lit_count(),
            self.braziers.len()
        );
        let says = if self.said_for > 0.0 {
            self.said.clone()
        } else {
            self.spots
                .zones
                .iter()
                .rev()
                .find(|(min, max, _)| {
                    here.x >= min.x && here.x <= max.x && here.y >= min.y && here.y <= max.y
                })
                .map(|(_, _, says)| says.clone())
                .unwrap_or_default()
        };
        let health = self.health as f32 / self.rules.max_health.max(1) as f32;
        let Some(hud) = &mut self.hud else {
            return;
        };
        hud.set_health(health);
        hud.set_found(&found);
        hud.set_notice(&says);
        hud.compositor.update(ctx.input, ctx.viewport, dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_dungeon_runs_controller_camera_lantern_and_sparks() {
        let mut config = EngineConfig::new("Dungeon", 1024, 673);
        config.physics_hz = 120;
        let scene = Scene2D::new(Dungeon::new().unwrap(), &config);
        let mut engine = GameEngine::new(config);
        engine.start(scene);
        let step = 1.0 / 60.0;
        engine.tick(step);
        engine.tick(step);
        let current = |engine: &GameEngine| {
            let scene = engine.scenes.active::<Scene2D<Dungeon>>().unwrap();
            let world = engine.scenes.world().unwrap();
            let game = &scene.app;
            assert!(game.failed.is_none(), "{:?}", game.failed);
            assert!(game.hud.is_some());
            assert!(!game.map.build_colliders(None).is_empty());
            assert!(!game.images.is_empty());
            assert!(!engine.frame().canvas.is_empty());
            assert!(engine.frame().lighting.is_some());
            assert_eq!(scene.camera.zoom, 1.0 / 3.0);
            let lamp_position = world.world_position(game.lantern.unwrap()).unwrap();
            let expected = game.hero_position(world).unwrap() + Vec2::new(0., 3.);
            assert!(
                lamp_position.distance(expected) < 0.01,
                "lantern at {lamp_position:?}, expected {expected:?}"
            );
            (
                game.hero_position(world).unwrap(),
                scene.camera.shown_position(),
                world
                    .get::<GameLight>(game.lantern.unwrap())
                    .unwrap()
                    .light
                    .enabled,
                game.sparks.iter().any(|spark| spark.life > 0.),
            )
        };
        let (spawn, camera, lamp, spark) = current(&engine);
        assert!(lamp && !spark);
        engine.push_input(InputEvent::key(Key::W, true));
        engine.push_input(InputEvent::key(Key::L, true));
        for _ in 0..24 {
            engine.tick(step);
        }
        engine.push_input(InputEvent::key(Key::W, false));
        engine.push_input(InputEvent::key(Key::L, false));
        engine.push_input(InputEvent::key(Key::Space, true));
        engine.tick(step);
        let (position, tracked, lamp, spark) = current(&engine);
        assert!(position.y > spawn.y + 10.);
        assert!(tracked.y > camera.y + 1.);
        assert!(!lamp && spark);
        engine.push_input(InputEvent::key(Key::L, true));
        engine.push_input(InputEvent::key(Key::F, true));
        engine.tick(step);
        assert!(engine.frame().lighting.is_none());
        engine.push_input(InputEvent::key(Key::F, false));
        engine.tick(step);
        engine.push_input(InputEvent::key(Key::F, true));
        engine.tick(step);
        assert!(current(&engine).2);
    }
}
