//! Starts the [`Landscape3D`] of a scene. Its templates become entities far below the ground, their models are loaded, and once
//! the crowns are measured the world gets its [`Streaming3D`].
use super::super::{CrownProfile, Streaming3D, authored, edits::Edits};
use super::{Landscape, Template};
use crate::assets2d::{Registry, SceneAssets};
use crate::assets3d::{CookTicket, MeshSource};
use crate::components3d::{Landscape3D, Material3D, PrototypeBlock3D};
use crate::scene::{EntityId, Spatial, Transform3D, World};
use crate::scene3d::{MeshState3D, Meshes3D, ReadyMesh3D};
use glam::Vec3;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

/// Metres. Nobody comes to where the templates are, and no light reaches them.
const FAR_BELOW: f32 = -65536.0;

/// The landscape of a world, from [`start`] on.
pub(crate) struct Live {
    /// What it was started with.
    of: Landscape3D,
    landscape: Landscape,
    edits: Option<Edits>,
    warning: Option<&'static str>,
    templates: Vec<EntityId>,
    step: Step,
}

enum Step {
    /// Until the first call of [`provide`].
    New(Box<Plan>),
    Loading(Box<Plan>, Requests),
    Measuring(Receiver<Result<Streaming3D, String>>),
    Done,
}

struct Plan {
    landscape: Landscape,
    of: Landscape3D,
    edits: Option<Edits>,
}

/// Models that are asked for as an entity asks for them, so each is loaded once.
struct Requests {
    library: Meshes3D,
    waiting: Vec<(usize, CookTicket)>,
    ready: HashMap<usize, ReadyMesh3D>,
    /// The template and why.
    failed: Vec<(usize, String)>,
}

impl Requests {
    fn new(landscape: &Landscape, library: &Meshes3D) -> Self {
        let mut service = library.lock();
        let models = landscape.templates.iter().enumerate().filter_map(|(at, template)| match template {
            Template::Model(mesh) => Some((at, mesh)),
            Template::Canopy | Template::Ground(..) => None,
        });
        let waiting = models.map(|(at, mesh)| (at, service.request(MeshSource::File(mesh.asset.clone()), mesh.plant()))).collect();
        drop(service);
        Self { library: library.clone(), waiting, ready: HashMap::new(), failed: Vec::new() }
    }

    /// Whether nothing is waited for any more.
    fn poll(&mut self, landscape: &Landscape) -> bool {
        let mut service = self.library.lock();
        self.waiting.retain(|&(at, ticket)| {
            match service.state(ticket) {
                MeshState3D::Waiting => return true,
                MeshState3D::Ready(ready) => {
                    self.ready.insert(at, ready);
                }
                MeshState3D::Failed(why) => {
                    let Template::Model(mesh) = &landscape.templates[at] else { unreachable!("only models are asked for") };
                    self.failed.push((at, format!("`{}`: {why}", mesh.asset.as_str())));
                }
            }
            service.release(ticket);
            false
        });
        self.waiting.is_empty()
    }
}

impl Drop for Requests {
    fn drop(&mut self) {
        if !self.waiting.is_empty() {
            let mut service = self.library.lock();
            self.waiting.drain(..).for_each(|(_, ticket)| service.release(ticket));
        }
    }
}

/// The [`Landscape3D`] that [`start`] would show, which is the first enabled one.
pub fn wanted(world: &World) -> Option<&Landscape3D> {
    world.iter().find_map(|(id, entity)| {
        let of = entity.enabled_components::<Landscape3D>().next()?;
        world.hierarchy_enabled(id).then_some(of)
    })
}

/// Whether a landscape was started, which may still be loading.
pub fn is_started(world: &World) -> bool {
    world.resources.contains::<Live>()
}

/// An informational message about a landscape that still opened. Each warning is handed out once.
pub fn take_warning(world: &mut World) -> Option<&'static str> {
    world.resources.get_mut::<Live>()?.warning.take()
}

/// Whether [`start`] put this entity into the world. It is far below the ground and nobody should see it.
pub fn is_template(world: &World, id: EntityId) -> bool {
    world.resources.get::<Live>().is_some_and(|live| live.templates.contains(&id))
}

/// Starts the landscape that is [`wanted`], in place of one that was started before. Call it once the scene is there, and again
/// when the component or its biome may be another one. If both are as they were, the landscape stays.
///
/// The result says whether there is one, which `render3d::trial::landscape` has to hear before the next frame. With an error the
/// world goes on without it.
pub fn start(world: &mut World, registry: &Registry, assets: &SceneAssets) -> Result<bool, String> {
    start_with_edits(world, registry, assets, None)
}

/// Starts a landscape with the editor's live edit store when there is one, so that unsaved strokes are visible in its cells.
pub fn start_with_edits(world: &mut World, registry: &Registry, assets: &SceneAssets, edits: Option<&Edits>) -> Result<bool, String> {
    let Some(of) = wanted(world).cloned() else {
        stop(world);
        return Ok(false);
    };
    let read = read(of, registry, assets, edits).inspect_err(|_| stop(world))?;
    let is_there = |live: &Live| {
        live.of == read.of && live.landscape == read.landscape && live.templates.iter().all(|id| world.entity(*id).is_some())
            && edits.is_none_or(|editor| live.edits.as_ref().is_some_and(|store| store.same_store(editor)))
    };
    if world.resources.get::<Live>().is_some_and(is_there) {
        return Ok(true);
    }
    stop(world);
    let names = read.landscape.names();
    let templates = names.into_iter().zip(&read.landscape.templates).map(|(name, template)| spawn(world, name, template)).collect();
    let (of, landscape) = (read.of.clone(), read.landscape.clone());
    let warning = read.edits.as_ref().is_some_and(Edits::has_old_files)
        .then_some("This project has landscape edits in an older format, so they are skipped.");
    world.resources.insert(Live { of, landscape, edits: read.edits.clone(), warning, templates, step: Step::New(Box::new(read)) });
    Ok(true)
}

fn read(of: Landscape3D, registry: &Registry, assets: &SceneAssets, edits: Option<&Edits>) -> Result<Plan, String> {
    if of.biome.is_empty() {
        return Err("Landscape3D: `biome` is empty. It names the prefab of the plants and the ground".to_owned());
    }
    let prefab = assets.prefab_spec(of.biome.as_str()).map_err(|error| format!("Landscape3D: {error}"))?;
    let landscape = Landscape::read(of.biome.as_str(), &prefab, registry)
        .map_err(|wrong| format!("Landscape3D: the biome `{}` has errors\n{}", of.biome.as_str(), wrong.join("\n")))?;
    let edits = if let Some(edits) = edits {
        Some(edits.clone())
    } else {
        (!of.edits.is_empty()).then(|| Edits::open(assets.assets().store(), of.edits.as_str())).transpose()
            .map_err(|error| format!("Landscape3D: `{}` can't be read: {error}", of.edits.as_str()))?
    };
    Ok(Plan { landscape, of, edits })
}

/// Takes the landscape out of the world, with all that [`start`] put there.
pub fn stop(world: &mut World) {
    let Some(live) = world.resources.remove::<Live>() else { return };
    if matches!(live.step, Step::Done) {
        world.resources.remove::<Streaming3D>();
    }
    for id in live.templates {
        world.destroy(id);
    }
}

fn spawn(world: &mut World, name: String, template: &Template) -> EntityId {
    let id = world.spawn(name);
    world.set_spatial(id, Spatial::D3(Transform3D::at(Vec3::Y * FAR_BELOW)));
    // Only the material of these two is of use.
    let block = PrototypeBlock3D { collision: false, ..Default::default() };
    match template {
        Template::Model(mesh) => {
            world.add(id, mesh.clone());
        }
        Template::Canopy => {
            world.add(id, block);
            world.add(id, Material3D { roughness: 0.98, two_sided: true, ..Default::default() });
        }
        Template::Ground(terrain, layers) => {
            world.add(id, block);
            world.add(id, (**terrain).clone());
            for layer in layers {
                world.add(id, layer.clone());
            }
        }
    }
    id
}

/// Goes on with what [`start`] began, without waiting for anything.
fn advance(world: &mut World, library: &Meshes3D) {
    let Some(live) = world.resources.get_mut::<Live>() else { return };
    live.step = match std::mem::replace(&mut live.step, Step::Done) {
        Step::Done => return,
        Step::New(plan) => {
            let requests = Requests::new(&plan.landscape, library);
            Step::Loading(plan, requests)
        }
        Step::Loading(mut plan, mut requests) => {
            if !requests.poll(&plan.landscape) {
                Step::Loading(plan, requests)
            } else if go_on_without(&mut plan.landscape, &mut requests.failed) {
                Step::Measuring(measure(*plan, std::mem::take(&mut requests.ready)))
            } else {
                let mut failed: Vec<_> = requests.failed.drain(..).map(|(_, why)| why).collect();
                failed.sort();
                return give_up(world, &format!("these models can't be used\n{}", failed.join("\n")));
            }
        }
        Step::Measuring(result) => match result.try_recv() {
            Err(TryRecvError::Empty) => Step::Measuring(result),
            Ok(Ok(streaming)) => {
                world.resources.insert(streaming);
                return;
            }
            Ok(Err(why)) => return give_up(world, &why),
            Err(TryRecvError::Disconnected) => return give_up(world, "its crowns can't be measured"),
        },
    };
}

/// A stand whose merged mesh can't be made shows its trees one by one, which only takes longer. Says whether that was all that
/// failed.
fn go_on_without(landscape: &mut Landscape, failed: &mut Vec<(usize, String)>) -> bool {
    failed.retain(|(at, why)| {
        let mut merged = landscape.stands.iter_mut().filter(|stand| stand.merged == Some(*at)).peekable();
        if merged.peek().is_none() {
            return true;
        }
        merged.for_each(|stand| stand.merged = None);
        crate::core::log_warning!("Landscape3D: the trees of a stand are drawn one by one: {why}");
        false
    });
    failed.is_empty()
}

fn give_up(world: &mut World, why: &str) {
    if let Some(live) = world.resources.remove::<Live>() {
        for id in live.templates {
            world.destroy(id);
        }
    }
    crate::core::log_error!("Landscape3D: {why}");
}

/// Reads every leaf of the trees, which takes longer than a frame.
fn measure(plan: Plan, models: HashMap<usize, ReadyMesh3D>) -> Receiver<Result<Streaming3D, String>> {
    let (done, result) = sync_channel(1);
    rayon::spawn(move || {
        use rayon::prelude::*;
        let Plan { landscape, of, edits } = plan;
        let crowns: HashMap<usize, CrownProfile> =
            landscape.measured().into_par_iter().filter_map(|at| Some((at, authored::crown(models.get(&at)?)))).collect();
        let biome = landscape.biome(&of, |at| crowns[&at].clone());
        let streaming = match edits {
            Some(edits) => biome.with_edits(edits),
            None => biome.streaming(),
        };
        // Nobody listens once the world is gone.
        _ = done.send(streaming.map_err(str::to_owned));
    });
    result
}

/// Goes on with what [`start`] began. Call it in every frame and before every tick. An engine does so for its scenes.
pub fn provide(world: &mut World, library: &Meshes3D) {
    if waits(world) {
        advance(world, library);
    }
}

/// Whether the landscape isn't there yet, so that a body would fall through it.
pub fn waits(world: &World) -> bool {
    world.resources.get::<Live>().is_some_and(|live| !matches!(live.step, Step::Done))
}

/// How many models are still to come, and one more until the crowns are measured.
pub fn remaining(world: &World) -> usize {
    world.resources.get::<Live>().map_or(0, |live| match &live.step {
        Step::New(plan) => plan.landscape.templates.len(),
        Step::Loading(_, requests) => requests.waiting.len() + 1,
        Step::Measuring(_) => 1,
        Step::Done => 0,
    })
}
