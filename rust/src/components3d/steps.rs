//! The sounds of steps: when a foot comes down, on what, and how loud. It is worked out once a tick, after physics, and
//! nothing in a game depends on it.

use std::collections::HashMap;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::assets3d::AssetPath;
use crate::physics3d::{ALL_LAYERS, CharacterBody3D, Filter, Physics3D, place};
use crate::scene::{Component, Context, Entity, EntityId, World};
use crate::sound3d::SoundRequests3D;

use super::limbs::{Soles, soles};
use super::{Animator3D, AudioSource3D, Ground3D, GroundMasks3D, PrototypeBlock3D};

/// Metres a second below which nobody takes a step.
const STANDS: f32 = 0.25;
/// Metres that a foot has to be lifted for the next step to count.
const LIFTED: f32 = 0.045;
/// Metres above the ground at which a foot is heard: a part of what it was lifted, between these two.
const COMES_DOWN: f32 = 0.2;
const DOWN: [f32; 2] = [0.012, 0.035];
/// Metres above and below its feet in which something without a body looks for the ground.
const REACH: f32 = 0.4;
/// Metres above the ground up to which it stands on it.
const NEAR: f32 = 0.2;
/// Metres in a tick from which on it was put somewhere else.
const JUMPED: f32 = 1.5;
/// Metres a second at which a landing is heard first, and at which it is as loud as it gets.
const FALLS: [f32; 2] = [1.5, 9.0];
/// How loud the slowest step is against one at full speed.
const SLOWEST: f32 = 0.25;
/// How much lower a landing sounds than a step.
const HEAVY: f32 = 0.85;
/// Ticks after which it looks again for a model with feet.
const LOOKS: u32 = 30;

/// Gives whoever walks the sounds of steps. It belongs on the entity with the [`CharacterBody3D`], or on anything else that
/// moves over the ground.
///
/// With an [`Animator3D`] on it or below it a step is heard when a foot of the model comes down. Without one, as in the first
/// person, it counts the way. What it stands on says which [`StepSound3D`] beside it is heard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Footsteps3D {
    /// The sound of a step wherever no `StepSound3D` beside it fits.
    pub audio: AssetPath,
    /// How loud a step at full speed is, from 0 for silent to 1.
    pub volume: f32,
    /// Metres a second from which on steps are as loud as they get. Slower ones are quieter.
    pub full_speed: f32,
    /// How much higher or lower each step sounds than the one before, from 0 for not at all to 0.5.
    pub variation: f32,
    /// How long a step is where no model shows its feet, against what is usual at that speed.
    pub stride: f32,
    /// How loud a landing after a jump or a fall is, against a step at full speed. 0 for none.
    pub landing: f32,
    /// Metres from which on nobody hears it.
    pub max_distance: f32,
    /// The layers of the colliders it walks on.
    pub layer: u32,
}

impl Default for Footsteps3D {
    fn default() -> Self {
        Self {
            audio: AssetPath::default(),
            volume: 0.6,
            full_speed: 6.0,
            variation: 0.08,
            stride: 1.0,
            landing: 1.3,
            max_distance: 25.0,
            layer: ALL_LAYERS,
        }
    }
}

impl Component for Footsteps3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ctx.resources.get_or_default::<Steps3D>().asked.push(ctx.entity);
        ctx.commands.observe_fixed::<Steps3D>(move |world| step(world, dt));
    }
}

/// A sound of [`Footsteps3D`] for one kind of ground. Several for the same ground take turns, so that not every step is the
/// same.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StepSound3D {
    /// The ground it is for, such as `gravel`. It fits when the name of the painted layer has this word in it, and where nothing
    /// is painted the tag, the name or the block material of what is walked on. Empty for wherever nothing else fits.
    pub ground: String,
    /// The sound of a step on it.
    pub audio: AssetPath,
}

impl Component for StepSound3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// How far everybody is in their walk. Among the resources of a [`World`].
#[derive(Default)]
pub struct Steps3D {
    asked: Vec<EntityId>,
    walks: HashMap<EntityId, Walk>,
}

#[derive(Default)]
struct Walk {
    /// Where it was a tick before. `None` for one that is new.
    at: Option<Vec3>,
    stands: bool,
    /// Metres a second downwards in the last tick in the air.
    falls: f32,
    /// Metres since the last step, for the time without feet.
    gone: f32,
    /// The model with the feet, and how high each was since it came down.
    model: Option<Model>,
    looked: u32,
    count: u32,
    /// Which of several sounds was heard last.
    last: usize,
}

struct Model {
    entity: EntityId,
    soles: Soles,
    top: [f32; 2],
}

/// A foot that came down.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    at: Vec3,
    /// From 0 to 1, before the volume of the component.
    loud: f32,
    lands: bool,
    on: EntityId,
}

fn step(world: &mut World, dt: f32) {
    let steps = world.resources.get_or_default::<Steps3D>();
    let (mut asked, mut walks) = (std::mem::take(&mut steps.asked), std::mem::take(&mut steps.walks));
    for &id in &asked {
        let Some(from) = world.get::<Footsteps3D>(id).cloned() else { continue };
        let walk = walks.entry(id).or_insert_with(|| {
            let wanted = sounds(world, id, &from).map(|(_, audio)| audio.clone()).collect::<Vec<_>>();
            let requests = world.resources.get_or_default::<SoundRequests3D>();
            wanted.into_iter().for_each(|audio| requests.get_ready(audio));
            Walk::default()
        });
        let Some(step) = walk.go_on(world, id, &from, dt) else { continue };
        let Some(sound) = walk.sound(world, id, &from, step) else { continue };
        world.resources.get_or_default::<SoundRequests3D>().play_at(sound, step.at);
    }
    walks.retain(|id, _| world.entity(*id).is_some());
    asked.clear();
    let steps = world.resources.get_or_default::<Steps3D>();
    (steps.asked, steps.walks) = (asked, walks);
}

/// All sounds of an entity with the ground they are for. The own one of the component comes first.
fn sounds<'a>(world: &'a World, id: EntityId, from: &'a Footsteps3D) -> impl Iterator<Item = (&'a str, &'a AssetPath)> {
    let others = world.entity(id).into_iter().flat_map(Entity::enabled_components::<StepSound3D>);
    std::iter::once(("", &from.audio))
        .chain(others.map(|sound| (sound.ground.trim(), &sound.audio)))
        .filter(|(_, audio)| !audio.as_str().is_empty())
}

/// What the ground is called at a place, the name that says most first.
fn names(world: &World, on: EntityId, at: Vec3) -> Vec<String> {
    let mut names = vec![];
    if let Some(ground) = Ground3D::asked(world, on) {
        let none = GroundMasks3D::default();
        let masks = world.resources.get::<GroundMasks3D>().unwrap_or(&none);
        names.extend(ground.under(masks, at).map(|(name, ..)| name.to_owned()));
    }
    if let Some(entity) = world.entity(on) {
        names.extend([entity.tag.clone(), entity.name.clone()]);
        names.extend(entity.components::<PrototypeBlock3D>().next().map(|block| block.material.clone()));
    }
    names.iter_mut().for_each(|name| name.make_ascii_lowercase());
    names
}

impl Walk {
    fn go_on(&mut self, world: &World, id: EntityId, from: &Footsteps3D, dt: f32) -> Option<Step> {
        let at = Vec3::from(world.world_matrix(id)?.translation);
        let was = self.at.replace(at).filter(|was| was.distance(at) < JUMPED && dt > 0.0);
        let physics = world.resources.get::<Physics3D>()?;
        let filter = Filter { mask: from.layer, exclude: Some(id), sensors: false };
        let body = world.get::<CharacterBody3D>(id).and_then(|_| physics.character(id));
        let under = |place: Vec3| {
            let hit = physics.raycast(Vec3::new(place.x, at.y + REACH, place.z), Vec3::NEG_Y, REACH * 2.0, filter)?;
            (hit.normal.y > 0.4 && hit.distance > 0.0).then_some(hit)
        };
        let near = || under(at).is_some_and(|hit| hit.distance < REACH + NEAR);
        let stands = body.map_or_else(near, |body| body.on_floor);
        let Some(was) = was else {
            // It has only just come here, and nobody heard how.
            (self.stands, self.falls, self.gone) = (stands, 0.0, 0.0);
            return None;
        };
        let mut moves = (at - was) / dt;
        if !stands {
            (self.stands, self.falls, self.gone) = (false, -moves.y, 0.0);
            self.model.iter_mut().for_each(|model| model.top = [0.0; 2]);
            return None;
        }
        if !std::mem::replace(&mut self.stands, true) {
            let falls = std::mem::take(&mut self.falls);
            let hit = under(at)?;
            let hard = (falls - FALLS[0]) / (FALLS[1] - FALLS[0]);
            let loud = (0.4 + 0.6 * hard.min(1.0)) * from.landing.max(0.0);
            return (hard > 0.0 && loud > 0.0).then_some(Step { at: hit.point, loud, lands: true, on: hit.entity });
        }
        // Whoever rides on something doesn't walk.
        moves -= body.map_or(Vec3::ZERO, |body| body.platform_velocity);
        let speed = moves.with_y(0.0).length();
        let place = self.came_down(world, id, speed, dt, from.stride)?;
        let hit = under(place).or_else(|| under(at))?;
        let share = (speed / from.full_speed.max(0.1)).clamp(0.0, 1.0);
        Some(Step { at: hit.point, loud: SLOWEST + (1.0 - SLOWEST) * share, lands: false, on: hit.entity })
    }

    /// Where a foot comes down in this tick, if one does.
    fn came_down(&mut self, world: &World, id: EntityId, speed: f32, dt: f32, stride: f32) -> Option<Vec3> {
        if self.model.as_ref().is_none_or(|model| !world.hierarchy_enabled(model.entity)) {
            self.model = None;
            if self.looked == 0 {
                self.model = model_of(world, id);
            }
            self.looked = (self.looked + 1) % LOOKS;
        }
        if let Some(model) = &mut self.model {
            if let Some(feet) = model.soles.now(world, model.entity) {
                self.gone = 0.0;
                let mut down = None;
                for ((place, height), top) in feet.into_iter().zip(&mut model.top) {
                    *top = top.max(height);
                    if *top > LIFTED && height < (*top * COMES_DOWN).clamp(DOWN[0], DOWN[1]) {
                        *top = height;
                        down = Some(place);
                    }
                }
                return down.filter(|_| speed > STANDS);
            }
            // Its file is another one now, or not read yet.
            self.model = None;
        }
        if speed <= STANDS {
            // The first step after a rest comes soon.
            self.gone = usual_step(STANDS) * 0.5;
            return None;
        }
        self.gone += speed * dt;
        if self.gone < usual_step(speed) * stride.max(0.1) {
            return None;
        }
        self.gone = 0.0;
        self.at
    }

    fn sound(&mut self, world: &World, id: EntityId, from: &Footsteps3D, step: Step) -> Option<AudioSource3D> {
        let all: Vec<_> = sounds(world, id, from).map(|(ground, audio)| (ground.to_ascii_lowercase(), audio)).collect();
        let named = |name: &String| all.iter().any(|(ground, _)| !ground.is_empty() && name.contains(ground.as_str()));
        let on = names(world, step.on, step.at).into_iter().find(named);
        let fits = |ground: &str| on.as_ref().map_or(ground.is_empty(), |on| !ground.is_empty() && on.contains(ground));
        let fitting: Vec<_> = all.iter().filter(|(ground, _)| fits(ground)).collect();
        let chance = self.chance();
        // Never the same one twice.
        self.last = match fitting.len() {
            0 => return None,
            1 => 0,
            many => (self.last + 1 + (chance[0] * (many - 1) as f32) as usize) % many,
        };
        let differs = 1.0 + (chance[1] * 2.0 - 1.0) * from.variation.clamp(0.0, 0.5);
        Some(AudioSource3D {
            clip: fitting[self.last].1.clone(),
            volume: (from.volume * step.loud * (0.85 + 0.15 * chance[2])).clamp(0.0, 1.0),
            pitch: if step.lands { differs * HEAVY } else { differs },
            max_distance: from.max_distance.max(1.0),
            ..Default::default()
        })
    }

    /// Three numbers from 0 to below 1, others for each step. They aren't those of the game, which a sound must not change.
    fn chance(&mut self) -> [f32; 3] {
        self.count = self.count.wrapping_add(1);
        [1u32, 2, 3].map(|salt| {
            let mixed = (self.count.wrapping_mul(0x9e37_79b9) ^ salt.wrapping_mul(0x85eb_ca6b)).wrapping_mul(0xc2b2_ae35);
            ((mixed ^ mixed >> 15).wrapping_mul(0x27d4_eb2f) >> 8) as f32 / (1 << 24) as f32
        })
    }
}

/// Metres of a step that a grown person takes at a speed, from a walk to a sprint.
fn usual_step(speed: f32) -> f32 {
    0.55 + 0.18 * speed.clamp(0.0, 9.0)
}

/// The first model with two feet on an entity or below it.
fn model_of(world: &World, id: EntityId) -> Option<Model> {
    let mut waiting = vec![id];
    while let Some(entity) = waiting.pop() {
        if world.get::<Animator3D>(entity).is_some()
            && world.hierarchy_enabled(entity)
            && let Some(soles) = soles(world, entity)
        {
            return Some(Model { entity, soles, top: [0.0; 2] });
        }
        waiting.extend(world.children_of(entity).into_iter().flatten());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::GroundLayer3D;
    use crate::physics3d::Collider3D;
    use crate::scene::{Spatial, Transform3D};

    /// A floor of 40 m with a name and a tag, and somebody at 1 m from its start.
    fn world(floor: &str, tag: &str) -> (World, EntityId) {
        let mut world = World::new();
        let ground = world.spawn(floor);
        world.entity_mut(ground).unwrap().tag = tag.into();
        world.set_spatial(ground, Spatial::D3(Transform3D::at(Vec3::new(0.0, -0.5, 0.0))));
        world.add(ground, Collider3D { size: Vec3::new(40.0, 1.0, 40.0), ..Default::default() });
        let hero = world.spawn("Hero");
        world.set_spatial(hero, Spatial::D3(Transform3D::at(Vec3::new(-19.0, 0.0, 0.0))));
        world.add(hero, Footsteps3D { audio: AssetPath::new("stone.wav"), variation: 0.0, ..Default::default() });
        for (ground, audio) in [("gravel", "gravel1.wav"), ("gravel", "gravel2.wav"), ("Wood", "wood.wav")] {
            world.add(hero, StepSound3D { ground: ground.into(), audio: AssetPath::new(audio) });
        }
        (world, hero)
    }

    /// Moves the hero for some ticks and gives what is heard, each with its place.
    fn go(world: &mut World, hero: EntityId, speed: Vec3, ticks: usize) -> Vec<(AudioSource3D, Vec3)> {
        for _ in 0..ticks {
            world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position += speed / 60.0;
            world.fixed_update(1.0 / 60.0);
        }
        world.resources.get_or_default::<SoundRequests3D>().take_placed()
    }

    fn files(heard: &[(AudioSource3D, Vec3)]) -> Vec<&str> {
        heard.iter().map(|(sound, _)| sound.clip.as_str()).collect()
    }

    #[test]
    fn somebody_without_feet_takes_steps_by_the_way() {
        let (mut world, hero) = world("Floor", "");
        assert_eq!(go(&mut world, hero, Vec3::ZERO, 60), []);
        let slow = go(&mut world, hero, Vec3::X * 1.5, 240);
        assert!((6..=8).contains(&slow.len()), "6 m in steps of 82 cm: {}", slow.len());
        assert!(files(&slow).iter().all(|file| *file == "stone.wav"));
        let fast = go(&mut world, hero, Vec3::X * 6.0, 120);
        assert!((6..=8).contains(&fast.len()), "12 m in steps of 1.63 m: {}", fast.len());
        assert!(fast[1].0.volume > slow[1].0.volume * 1.5, "{} {}", fast[1].0.volume, slow[1].0.volume);
        assert!(fast.iter().all(|(sound, at)| sound.volume <= 0.6 && at.y.abs() < 1e-3));
        // Put somewhere else, it has not walked there.
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::new(-19.0, 0.0, 0.0);
        assert_eq!(go(&mut world, hero, Vec3::ZERO, 30), []);
    }

    #[test]
    fn the_ground_decides_about_the_sound() {
        let (mut on_gravel, hero) = world("Wet gravel path", "");
        let heard = go(&mut on_gravel, hero, Vec3::X * 4.0, 240);
        let heard = files(&heard);
        assert!(heard.len() > 8 && heard.windows(2).all(|two| two[0] != two[1]), "they take turns: {heard:?}");
        assert!(heard.iter().all(|file| file.starts_with("gravel")));
        // A tag comes before a name.
        let (mut tagged, hero) = world("Gravel", "wood");
        assert!(files(&go(&mut tagged, hero, Vec3::X * 4.0, 60)).iter().all(|file| *file == "wood.wav"));
        let (mut painted, hero) = world("Floor", "wood");
        let ground = painted.find("Floor").unwrap();
        painted.add(ground, Ground3D::default());
        painted.add(ground, GroundLayer3D::default());
        // A layer without a name says nothing.
        let heard = go(&mut painted, hero, Vec3::X * 4.0, 120);
        assert!(heard.len() > 2 && files(&heard).iter().all(|file| *file == "wood.wav"), "{:?}", files(&heard));
        // One that is switched off isn't heard, and that for all other ground takes its place.
        let entity = painted.entity(hero).unwrap();
        let wood = entity.component_infos().filter(|info| info.type_id == std::any::TypeId::of::<StepSound3D>()).last().unwrap().id;
        painted.set_enabled(wood, false);
        let heard = go(&mut painted, hero, Vec3::X * 4.0, 120);
        assert!(heard.len() > 2 && files(&heard).iter().all(|file| *file == "stone.wav"), "{:?}", files(&heard));
    }

    #[test]
    fn a_landing_is_heard_once_and_a_small_step_down_is_not() {
        let (mut world, hero) = world("Floor", "");
        go(&mut world, hero, Vec3::ZERO, 2);
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position.y = 1.0;
        assert_eq!(go(&mut world, hero, Vec3::ZERO, 2), []);
        let heard = go(&mut world, hero, Vec3::NEG_Y * 6.0, 10);
        assert_eq!(heard.len(), 1);
        assert!(heard[0].0.pitch < 0.9 && heard[0].0.volume > 0.4, "{:?}", heard[0]);
    }

    #[test]
    fn steps_have_their_own_chance() {
        let mut walk = Walk::default();
        let all: Vec<_> = (0..1000).map(|_| walk.chance()).collect();
        for at in 0..3 {
            let mean = all.iter().map(|three| three[at]).sum::<f32>() / 1000.0;
            assert!((mean - 0.5).abs() < 0.05, "{mean}");
            assert!(all.iter().all(|three| (0.0..1.0).contains(&three[at])));
        }
    }
}
