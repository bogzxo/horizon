//! Things that break into pieces. The pieces are cut when the thing is cooked, by what it is made of, and lie ready as long as
//! it is whole. Physics says when it breaks and where the pieces go, and each keeps its number from the cooker to the picture.

mod apart;

use std::any::TypeId;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::assets3d::{AssetPath, PiecesOf, Whole};
use crate::blockout3d::pieces::{Cutting, MOST_PIECES, Pattern};
use crate::nature::{Breaks, SurfaceType, turns};
use crate::physics3d::pose::world_pose;
use crate::physics3d::{Breakable3DSetup, Fragments3D, Physics3D, PiecePlace3D, ShapeData, ShapeKey, SharedData, place};
use crate::render3d::nanite::mesh3d::rig::Rig;
use crate::scene::{Component, Context, EntityId, SeenChanges, World};

use super::{Mesh3D, block_tree, made_of};
pub use apart::Look3D;

/// Lets the model or block beside it break into pieces when something hits it hard enough. What it is made of says how: stone
/// into lumps, wood into splinters, glass and clay into shards.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Breakable3D {
    /// About how many chunks it breaks into, from 2 to 256.
    pub chunks: u32,
    /// How much it bears, as a multiple of what is usual for what it is made of. With 2 it takes a blow twice as hard.
    pub strength: f32,
    /// Another number gives other pieces.
    pub seed: u32,
    /// The texture on the fracture surfaces, one repeat to a metre. Without one they look like the thing itself. A Material3D
    /// with the slot `interior` can say more, and goes before it.
    pub interior: AssetPath,
    pub(crate) broken: Option<Box<Broken>>,
}

/// Where the pieces are after the last tick, and one tick before.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Broken {
    scale: Vec3,
    /// How much has come loose.
    share: f32,
    now: Vec<PiecePlace3D>,
    before: Vec<PiecePlace3D>,
}

impl Default for Breakable3D {
    fn default() -> Self {
        Self { chunks: 24, strength: 1.0, seed: 0, interior: AssetPath::default(), broken: None }
    }
}

impl Component for Breakable3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        ctx.resources.get_or_default::<Pieces3D>();
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ctx.resources.get_or_default::<Pieces3D>();
        ctx.commands.every_fixed::<Pieces3D>(turns::READERS, |world, _| read(world));
        Physics3D::request(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Breakable3D {
    /// Whether it is in pieces.
    pub fn is_broken(&self) -> bool {
        self.broken.is_some()
    }

    /// How much of it has come loose, from 0 for whole to 1 for nothing that still stands. Pieces that are gone since count too.
    pub fn broken(&self) -> f32 {
        self.broken.as_ref().map_or(0.0, |broken| broken.share)
    }

    /// Whether a piece has moved in the last tick.
    pub(crate) fn is_moving(&self) -> bool {
        self.broken.as_ref().is_some_and(|broken| broken.now != broken.before)
    }

    /// Where the pieces are for a picture `alpha` of the way from the last tick to the next, as seen from the thing, which is at
    /// `matrix` in it. In `rig` each piece has a joint that rests in its middle, and `into` gets the places of those.
    pub(crate) fn joints(&self, rig: &Rig, matrix: &Affine3A, alpha: f32, into: &mut Vec<Affine3A>) {
        into.clear();
        let back = matrix.inverse();
        let Some(broken) = self.broken.as_ref().filter(|_| back.is_finite()) else {
            return into.extend(rig.joints.iter().map(|joint| joint.rest.matrix()));
        };
        let gone = PiecePlace3D { position: Vec3::ZERO, rotation: Quat::IDENTITY, size: 0.0 };
        into.extend(rig.joints.iter().enumerate().map(|(piece, joint)| {
            let [now, before] = [&broken.now, &broken.before].map(|all| all.get(piece).copied().unwrap_or(gone));
            // It turns around its middle, and the space of the whole may be far from that.
            let middle = |at: PiecePlace3D| at.position + at.rotation * (joint.rest.translation * broken.scale);
            // Nothing can be turned back that has no size at all.
            let size = (before.size + (now.size - before.size) * alpha).max(1e-3);
            let place = middle(before).lerp(middle(now), alpha);
            let turn = before.rotation.slerp(now.rotation, alpha);
            back * Affine3A::from_scale_rotation_translation(broken.scale * size, turn, place)
        }));
    }
}

/// Newton seconds that tear a square metre of it. They aren't those of a book, because nothing would break then that a figure
/// or a ball can hit. What counts is that glass goes before clay, clay before brick and brick before stone.
fn toughness(kind: SurfaceType) -> f32 {
    match kind {
        SurfaceType::Glass => 200.0,
        SurfaceType::Clay => 300.0,
        SurfaceType::Ice => 400.0,
        SurfaceType::Snow | SurfaceType::Sand | SurfaceType::Earth | SurfaceType::Mud | SurfaceType::Grass | SurfaceType::Gravel => 250.0,
        SurfaceType::Plastic => 900.0,
        SurfaceType::Brick => 800.0,
        SurfaceType::Stone => 1_500.0,
        SurfaceType::Auto | SurfaceType::Wood => 1_200.0,
        SurfaceType::Cloth | SurfaceType::Flesh => 3_000.0,
        SurfaceType::Metal => 20_000.0,
    }
}

/// Metres that it still holds itself out to the side of what supports it, once it is broken. 0 for what bends and doesn't fall.
fn span(kind: SurfaceType) -> f32 {
    match kind {
        SurfaceType::Snow | SurfaceType::Sand | SurfaceType::Earth | SurfaceType::Mud | SurfaceType::Grass | SurfaceType::Gravel => 0.2,
        SurfaceType::Glass | SurfaceType::Clay | SurfaceType::Brick => 0.4,
        SurfaceType::Stone => 0.5,
        SurfaceType::Ice => 1.0,
        SurfaceType::Auto | SurfaceType::Wood => 1.2,
        SurfaceType::Plastic => 1.5,
        SurfaceType::Cloth | SurfaceType::Flesh | SurfaceType::Metal => 0.0,
    }
}

fn pattern(kind: SurfaceType) -> Pattern {
    match kind.facts().breaks {
        // Somebody wants it to break all the same.
        Breaks::Lumps | Breaks::Never => Pattern::Lumps,
        Breaks::Splinters => Pattern::Splinters,
        Breaks::Shards => Pattern::Shards,
        Breaks::Crumbs => Pattern::Crumbs,
    }
}

/// How much something breakable may be scaled up or down in the game before it is cut anew.
const STRETCHES: f32 = 1.25;

/// What an entity breaks into. `None` for one that doesn't.
pub(crate) fn pieces_of(world: &World, id: EntityId) -> Option<PiecesOf> {
    plan_of(world, id).map(|(pieces, ..)| pieces)
}

fn plan_of(world: &World, id: EntityId) -> Option<(PiecesOf, SurfaceType, f32)> {
    let entity = world.entity(id)?;
    // The first one counts, also if that is switched off.
    let info = entity.component_infos().find(|info| info.type_id == TypeId::of::<Breakable3D>())?;
    let breaks = world.component::<Breakable3D>(info.id).filter(|_| info.enabled)?;
    let model = entity.enabled_components::<Mesh3D>().find(|mesh| !mesh.asset.is_empty());
    let of = match model {
        Some(mesh) => Whole::Model(mesh.asset.clone()),
        None => Whole::Block(block_tree(world, id)?),
    };
    let kind = made_of(world, id, None);
    // Where it hangs on something that is turned, the last digits of its size are noise.
    let scale = world_pose(world, id)?.scale.abs().map(|along| (along * 1e3).round().max(1.0) / 1e3);
    let pieces = breaks.chunks.clamp(2, MOST_PIECES as u32);
    let cutting = Cutting { pieces, seed: breaks.seed, pattern: pattern(kind), scale };
    let strength = if breaks.strength.is_finite() { breaks.strength.max(0.0) } else { 1.0 };
    Some((PiecesOf { of, cutting }, kind, strength))
}

/// What can break in a world, and what each thing breaks into. It is worked out from the scene, so no snapshot has it.
#[derive(Default)]
pub struct Pieces3D {
    looked: SeenChanges,
    things: BTreeMap<EntityId, Thing>,
    made: Vec<Made>,
    /// Those whose component says that they are broken.
    shown: Vec<EntityId>,
    /// Whom physics has to forget.
    dropped: Vec<EntityId>,
    puffs: VecDeque<Puff>,
    /// How many there ever were.
    count: u64,
    /// The only thing that is cut, while somebody looks at its pieces without a game. Physics isn't told then.
    only: Option<EntityId>,
    /// There is neither a block nor a model that could be cut.
    nothing: bool,
}

struct Thing {
    pieces: Arc<PiecesOf>,
    kind: SurfaceType,
    strength: f32,
    /// Physics knows about it.
    told: bool,
}

/// Equal things share their pieces.
pub(crate) struct Made {
    pub pieces: Arc<PiecesOf>,
    pub cooked: Option<Result<Cooked, String>>,
    /// What the cooker had ended when it was asked last.
    pub asked: Option<u64>,
}

/// What physics needs of pieces that are cooked.
#[derive(Clone)]
pub(crate) struct Cooked {
    key: ShapeKey,
    shape: SharedData,
}

impl Cooked {
    /// `None` if there is nothing of the kind in the mesh.
    pub fn of(rig: Option<&Arc<Rig>>) -> Option<Self> {
        let bytes = &rig?.beside;
        let fragments = Fragments3D::from_bytes(bytes)?;
        Some(Self { key: ShapeKey(blake3::hash(bytes).into()), shape: SharedData::new(ShapeData::Fragments(fragments)) })
    }

    fn is(&self, rig: Option<&Arc<Rig>>) -> bool {
        rig.is_some_and(|rig| self.key == ShapeKey(blake3::hash(&rig.beside).into()))
    }

    /// Makes the shapes of the pieces at a size, or the tick in which the thing breaks would have to.
    pub fn work_out(&self, scale: Vec3) {
        self.shape.work_out(&[(scale, false)]);
    }
}

impl Made {
    /// The answer of the cooker, whenever there is one.
    pub fn answer(&mut self, answer: Result<Option<&Arc<Rig>>, String>) {
        self.cooked = Some(match answer {
            Ok(rig) => {
                if matches!(&self.cooked, Some(Ok(cooked)) if cooked.is(rig)) {
                    return;
                }
                Cooked::of(rig).ok_or_else(|| "its cooked file is of another kind".to_owned())
            }
            Err(why) => Err(why),
        });
    }
}

/// Dust and splinters, for the picture alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Puff {
    pub place: Vec3,
    /// Metres from the middle to where it ends.
    pub size: f32,
    pub velocity: Vec3,
    pub kind: SurfaceType,
    /// How many pieces have become splinters.
    pub splinters: u32,
}

/// How many puffs are kept for a picture, which may come after several ticks.
const PUFFS: usize = 64;

impl Pieces3D {
    /// Whether nothing in the world can break.
    pub(crate) fn is_empty(&self) -> bool {
        self.things.is_empty()
    }

    /// How many things aren't cut yet, as far as somebody has [looked](Self::wanted). Equal ones count once.
    pub(crate) fn uncut(&self) -> usize {
        self.made.iter().filter(|made| made.cooked.is_none()).count()
    }

    /// What an entity breaks into, once somebody has looked.
    pub(crate) fn of(&self, id: EntityId) -> Option<&Arc<PiecesOf>> {
        self.things.get(&id).map(|thing| &thing.pieces)
    }

    /// Those since the last time that the same `seen` was given.
    pub(crate) fn puffs(&self, seen: &mut u64) -> impl Iterator<Item = &Puff> {
        let new = self.count.saturating_sub(std::mem::replace(seen, self.count));
        self.puffs.iter().skip(self.puffs.len().saturating_sub(usize::try_from(new).unwrap_or(usize::MAX)))
    }

    /// Looks through what has changed in the world, and gives everything that has to be cooked for it.
    pub(crate) fn wanted(&mut self, world: &World) -> &mut [Made] {
        let mut gone = false;
        match world.changes_since(&mut self.looked) {
            Some(changes) => {
                for slot in changes {
                    match world.entity_in(slot) {
                        Some((id, _)) => self.look(world, id),
                        None => gone = true,
                    }
                }
            }
            None => {
                self.shown.clear();
                gone = true;
                for (id, entity) in world.iter() {
                    if self.only.is_none() && entity.components::<Breakable3D>().any(Breakable3D::is_broken) {
                        self.shown.push(id);
                    }
                    self.look(world, id);
                    // It may be another physics than before.
                    if let Some(thing) = self.things.get_mut(&id) {
                        thing.told = false;
                    }
                }
            }
        }
        if gone {
            self.things.retain(|id, _| world.contains(*id));
        }
        self.made.retain(|made| self.things.values().any(|thing| Arc::ptr_eq(&thing.pieces, &made.pieces)));
        &mut self.made
    }

    fn look(&mut self, world: &World, id: EntityId) {
        if self.only.is_some_and(|only| only != id) {
            return;
        }
        let known = self.things.get(&id);
        let has = world.get::<Breakable3D>(id).is_some();
        if known.is_none() && !has {
            return;
        }
        // What lies in pieces has them, whatever becomes of the block that it was.
        if known.is_some() && has && self.shown.binary_search(&id).is_ok() {
            return;
        }
        let Some((mut pieces, kind, strength)) = plan_of(world, id) else {
            if self.things.remove(&id).is_some() {
                self.dropped.push(id);
            }
            return;
        };
        if let Some(known) = known {
            let was = known.pieces.cutting.scale;
            let near = |a: Vec3, b: Vec3| (a / b).max_element() < STRETCHES;
            if near(was, pieces.cutting.scale) && near(pieces.cutting.scale, was) {
                pieces.cutting.scale = was;
            }
            if (&*known.pieces, known.kind, known.strength) == (&pieces, kind, strength) {
                return;
            }
        }
        let same = self.made.iter().find(|made| *made.pieces == pieces).map(|made| made.pieces.clone());
        let pieces = same.unwrap_or_else(|| {
            let pieces = Arc::new(pieces);
            self.made.push(Made { pieces: pieces.clone(), cooked: None, asked: None });
            pieces
        });
        self.things.insert(id, Thing { pieces, kind, strength, told: false });
    }

    /// Tells physics about everything that is ready, and says of what is new which shapes it will need at which size.
    pub(crate) fn tell(&mut self, world: &mut World) -> Vec<(Cooked, Vec3)> {
        if self.only.is_some() {
            self.tell_the_picture(world);
            return vec![];
        }
        if self.things.is_empty() && self.dropped.is_empty() {
            return vec![];
        }
        let mut new = vec![];
        let Self { things, made, dropped, .. } = self;
        let physics = world.resources.get_or_default::<Physics3D>();
        dropped.drain(..).for_each(|id| physics.remove_breakable(id));
        for Cooked { key, shape } in made.iter().filter_map(|made| made.cooked.as_ref()?.as_ref().ok()) {
            if physics.shapes().get(*key).is_none() {
                physics.shapes_mut().insert_shared(*key, shape.clone());
            }
        }
        let mut faults = vec![];
        for (id, thing) in things.iter_mut() {
            let Some(made) = made.iter().find(|made| Arc::ptr_eq(&made.pieces, &thing.pieces)) else { continue };
            let key = match &made.cooked {
                None => continue,
                Some(Err(why)) => {
                    if !std::mem::replace(&mut thing.told, true) {
                        faults.push((*id, why.clone()));
                    }
                    continue;
                }
                Some(Ok(cooked)) => cooked.key,
            };
            let facts = thing.kind.facts();
            let setup = Breakable3DSetup {
                pieces: key,
                toughness: toughness(thing.kind) * thing.strength,
                // Physics weighs what nobody knows as wood too.
                density: thing.kind.known().unwrap_or(SurfaceType::Wood).facts().density,
                friction: facts.friction,
                restitution: 0.05,
                span: span(thing.kind) * thing.strength,
                stays: 0.0,
            };
            // It does nothing where it is the same.
            physics.set_breakable(*id, &setup);
            if !std::mem::replace(&mut thing.told, true)
                && let Some(Ok(cooked)) = &made.cooked
            {
                new.push((cooked.clone(), *id));
            }
        }
        // The picture gets the pieces of a thing from here, and only looks at what has changed.
        for (_, id) in &new {
            world.get_mut::<Breakable3D>(*id);
        }
        for (id, why) in faults {
            let name = world.entity(id).map_or("", |entity| entity.name.as_str());
            let message = format!("'{name}' can't break: {why}.");
            world.resources.get_or_default::<Physics3D>().report(id, message);
        }
        new.into_iter().filter_map(|(cooked, id)| Some((cooked, world_pose(world, id)?.scale))).collect()
    }
}

/// After physics. Lets the components know where the pieces are, and the picture what flies up.
fn read(world: &mut World) {
    let Some(physics) = world.resources.get::<Physics3D>() else { return };
    let broken: Vec<EntityId> = physics.broken().collect();
    let puffs: Vec<Puff> = physics
        .breaks()
        .iter()
        .map(|one| {
            let dust = physics.dust().iter().filter(|dust| dust.entity == one.entity);
            let (count, sum) = dust.fold((0, Vec3::ZERO), |(count, sum), dust| (count + 1, sum + dust.velocity));
            Puff {
                place: one.point,
                size: one.size.max(0.1),
                velocity: sum / (count.max(1) as f32),
                kind: made_of(world, one.entity, Some(one.point)),
                splinters: count,
            }
        })
        .collect();
    let mut places = vec![];
    for id in &broken {
        let Some(physics) = world.resources.get::<Physics3D>() else { return };
        physics.pieces(*id, &mut places);
        let share = physics.broken_share(*id);
        let known = world.get::<Breakable3D>(*id).map(|breaks| breaks.broken.as_ref());
        let first = match known {
            None => continue,
            // Asking for it to change it counts as a change.
            Some(Some(old)) if old.now == places && old.before == places && old.share == share => continue,
            Some(Some(_)) => None,
            Some(None) => {
                let (Some(was), Some(now)) = (world.interpolated_matrix(*id, 0.0), world_pose(world, *id)) else { continue };
                let (_, rotation, position) = was.to_scale_rotation_translation();
                let whole = PiecePlace3D { position, rotation: rotation.normalize(), size: 1.0 };
                Some(Broken { scale: now.scale, share, now: vec![whole; places.len()], before: vec![] })
            }
        };
        let Some(breaks) = world.get_mut::<Breakable3D>(*id) else { continue };
        if let Some(first) = first {
            breaks.broken = Some(Box::new(first));
        }
        if let Some(broken) = &mut breaks.broken {
            std::mem::swap(&mut broken.before, &mut broken.now);
            broken.now.clone_from(&places);
            broken.share = share;
        }
    }
    let all = world.resources.get_or_default::<Pieces3D>();
    all.count += puffs.len() as u64;
    all.puffs.extend(puffs);
    all.puffs.drain(..all.puffs.len().saturating_sub(PUFFS));
    let before = std::mem::replace(&mut all.shown, broken);
    // Somebody has made these whole again.
    let whole: Vec<_> = before.into_iter().filter(|id| all.shown.binary_search(id).is_err()).collect();
    for id in whole {
        if let Some(breaks) = world.get_mut::<Breakable3D>(id) {
            breaks.broken = None;
        }
    }
}
