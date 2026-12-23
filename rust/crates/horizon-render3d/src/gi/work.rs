//! Which probe is drawn next, and where it stands.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use horizon_core::log_warning;
use horizon_nanite::gpu::{C_REQUESTS, GpuEnvironment, GpuLight};

use super::ease::ease;
use super::grid::{Grid, rows};
use super::keep::{self, Progress, Saving, Unfinished};
use super::sight::{Ball, Far, Tiles, UNKNOWN};
use super::stood::{Shape, Stood};
use super::{Field, GATHER_PASS, LIGHT, PASSES, PLACE, SIGHT, Stage, is_wanted};
use crate::capture::{Capture, FACES, NEAR, Studio};
use crate::frame::Passes;
use crate::resources::{Gpu, SceneResources, storage_buffer, uniform_buffer};
use crate::sky::bind;
use crate::{LightProbeVolume, RenderWorld3D};

/// Times a probe is drawn at least after something changed. Each one takes the light one bounce further.
const ROUNDS: u8 = 4;
/// Rounds after those for the probes whose light still changes.
const MORE_ROUNDS: u32 = 24;
/// The change that is too small for another round, as a part of a probe's own light and of that of the brightest one.
const SMALL: [f32; 2] = [0.01, 1.0e-4];
/// Times a probe is moved before it is given up.
const MOVES: u8 = 4;
/// Cameras whose sun has shadows. A face without them would let the sun into every room.
const SUN_CAMERAS: usize = 4;
/// Probes that may be finished in a frame.
const ANSWERS: usize = 64;
/// Frames in which a volume comes in once its probes have light.
const FADE: f32 = 30.0;
/// Frames without a new mesh before probes are drawn. While a scene loads, each new mesh would have all of them drawn again.
const CALM: u32 = 8;
/// Metres from its place in the grid where a probe begins to look for one. Walls and floors are at round places as grids are,
/// and exactly on a surface rounding would decide on which side of it a probe stands.
const BESIDE: Vec3 = Vec3::new(0.0031, 0.0047, 0.0023);
/// Pages a face may ask for. If it misses more it asks again.
const PAGES: u64 = 128;
/// `Gi::piece` of a game.
pub const PIECE: u32 = 4096;
/// Bytes of how many pages a face misses, and which.
const ASKED: u64 = 8 + PAGES * 8;
/// Times a probe looks around at most while pages are missing. The show's room takes four. Where a camera moves pages may come
/// all the time, and a volume must not wait for that.
const PATIENCE: u8 = 12;

/// `Gather` in gather.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuGather {
    to_world: [[f32; 4]; 3],
    moved: [f32; 3],
    first: u32,
    counts: [u32; 3],
    index: u32,
    cell: [u32; 3],
    slot: u32,
}

/// `Answer` in gather.wgsl: what a probe has around it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Around {
    /// The part of all directions in which it sees the back of a surface.
    backs: f32,
    /// Metres to the nearest back and the nearest front.
    back: f32,
    front: f32,
    /// The mean from all directions.
    light: f32,
    to_back: [f32; 3],
    pad1: f32,
    to_front: [f32; 3],
    pad2: f32,
    far: Far,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Stays,
    /// To this distance from its place in the grid.
    Moves(Vec3),
    Off,
}

/// Where a probe should stand that is `moved` from its place in a grid with this spacing.
fn judge(around: &Around, moved: Vec3, spacing: f32, moves_left: bool) -> Verdict {
    let most = spacing * 0.45;
    let air = spacing * 0.2;
    if around.backs > 0.25 {
        // Inside of something: out through the nearest of its walls, and a little away from it.
        let out = |air: f32| moved + Vec3::from(around.to_back) * (around.back + air);
        let far = [air, air * 0.5, air * 0.25].map(out).into_iter().find(|to| to.length() <= most);
        return match far {
            Some(to) if moves_left => Verdict::Moves(to),
            _ => Verdict::Off,
        };
    }
    if around.front < air && moves_left {
        let to = moved - Vec3::from(around.to_front) * (air - around.front);
        if to.length() <= most && to.distance(moved) > spacing * 0.02 {
            return Verdict::Moves(to);
        }
    }
    if around.front < NEAR * 2.0 { Verdict::Off } else { Verdict::Stays }
}

/// What is known of a probe since it was drawn.
#[derive(Clone, Copy, Debug)]
struct Answer {
    around: Around,
    /// Some of what it saw was coarser than it should be, because pages were missing.
    coarse: bool,
    /// Another probe of its frame missed a page. Of all that miss it in a frame only the first one asks, so this one may have
    /// missed it too and doesn't know.
    unsure: bool,
    /// Its faces are from more than one frame, and `unsure` only knows about the last.
    spans: bool,
}

impl Answer {
    /// Whether a place can't be found from this yet. One that already gives light only waits for what it missed itself.
    fn looks_again(&self, lit: bool, missed_in_round: bool) -> bool {
        self.coarse || !lit && (self.unsure || self.spans && missed_in_round)
    }
}

/// First each probe looks for a place, for which nobody needs any light. Then it is drawn where it stands.
#[derive(Clone, Copy, Debug)]
struct Probe {
    /// The volume it belongs to.
    grid: u16,
    /// It has no place yet, or what stands around it isn't what it was.
    looks: bool,
    /// Times it looked while pages were missing.
    waited: u8,
    /// Times it will be drawn again.
    left: u8,
    moves: u8,
    counts: bool,
    /// It has been drawn in this round.
    asked: bool,
    answer: Option<Answer>,
    /// It has been drawn with light since the volume is there.
    lit: bool,
    /// How far it is from its place in the grid. What the GPU shows stays where it was until it is drawn here with light.
    at: Vec3,
    /// What it had around it the last time, and how far that was from the time before.
    light: f32,
    change: f32,
}

impl Probe {
    /// Looks for its place from the beginning, whatever it knew. So the place depends on nothing but what stands around it.
    fn look(&mut self) {
        (self.looks, self.waited, self.moves, self.at) = (true, 0, MOVES, BESIDE);
        (self.left, self.asked, self.answer) = (ROUNDS, false, None);
    }
    fn progress(&self) -> Progress {
        let answer = self.answer;
        let is = [
            self.looks,
            self.counts,
            self.asked && answer.is_some(),
            self.lit,
            answer.is_some(),
            answer.is_some_and(|a| a.coarse),
            answer.is_some_and(|a| a.unsure),
            answer.is_some_and(|a| a.spans),
        ];
        Progress {
            at: self.at.into(),
            is: (0..).zip(is).map(|(at, is)| u32::from(is) << at).sum(),
            times: [self.waited, self.left, self.moves, 0],
            light: self.light,
            change: self.change,
            pad: 0,
            around: answer.map_or(Zeroable::zeroed(), |answer| answer.around),
        }
    }
    /// As it was when it had come so far.
    fn at_progress(grid: u16, from: &Progress) -> Self {
        let is = |at: u32| from.is >> at & 1 != 0;
        let [waited, left, moves, _] = from.times;
        Self {
            grid,
            looks: is(0),
            waited: waited.min(PATIENCE),
            left: left.min(ROUNDS),
            moves: moves.min(MOVES),
            counts: is(1),
            asked: is(2),
            answer: is(4).then_some(Answer { around: from.around, coarse: is(5), unsure: is(6), spans: is(7) }),
            lit: is(3),
            at: from.at.into(),
            light: from.light,
            change: from.change,
        }
    }
    /// Whether it gives all the light it can for now, or none for good.
    fn has_light(&self) -> bool {
        !self.looks && (self.lit || !self.counts)
    }
    /// Whether it is drawn in a round in which probes look for places, or in one for light.
    fn is_next(&self, looking: bool) -> bool {
        if looking { self.looks } else { self.left > 0 }
    }
}

/// Whether the light around a probe is still on its way when the brightest one has `most`.
fn is_unsettled(probe: &Probe, most: f32) -> bool {
    probe.counts && probe.change > (probe.light * SMALL[0]).max(most * SMALL[1])
}

const FREE: u8 = 0;
const MAPPING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;

/// Answers on their way to the processor.
struct Copy {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    probes: Vec<u32>,
    /// The first of them was begun in an earlier frame.
    spans: bool,
}

/// What the light depends on besides what stands in the world.
#[derive(Default)]
struct Seen {
    environment: GpuEnvironment,
    lights: Vec<GpuLight>,
    /// Meshes that were loaded.
    meshes: u32,
}

pub struct Work {
    capture: Capture,
    /// By place in `PASSES`, from `LIGHT` on.
    stages: [Stage; 3],
    gather: wgpu::Buffer,
    answers: wgpu::Buffer,
    /// The pages that each face of the current probe misses, and those of all probes that `answers` is about.
    asked: [wgpu::Buffer; 2],
    copies: Vec<Copy>,
    probes: Vec<Probe>,
    /// By probe, how far it saw when it was drawn last.
    far: Vec<Far>,
    tiles: Tiles,
    stood: Stood,
    /// Something moved, and light that changes with it goes on from probe to probe.
    spreads: bool,
    made_for: Vec<LightProbeVolume>,
    /// The generation of the field that the groups belong to.
    groups: Option<(u64, [wgpu::BindGroup; 3])>,
    /// The probe whose faces are being drawn, and the next of them.
    current: Option<(u32, u32)>,
    /// Counts up through the probes.
    next: u32,
    /// This round is for places. All probes of a round are drawn before any of them moves or counts, so when their answers
    /// come makes no difference.
    looking: bool,
    /// Pages that had come when the last round ended.
    came: u64,
    /// Rounds that were added because light still changed.
    added: u32,
    seen: Seen,
    /// Faces drawn ahead of this frame.
    faces: u32,
    /// There are too many views to draw any, or the settings allow none.
    rests: bool,
    /// Frames since the last mesh came to be drawn.
    calm: u32,
    /// The light came from a file, and this stood in the scene then. Nobody knows yet whether it still does.
    saved: Option<[u64; 2]>,
    /// The light is another one than that of the file.
    new: bool,
    /// Faces drawn since the last file, or since something changed.
    unsaved: u32,
    /// The light in the scene changed, and there may be a file for what it is now.
    look: bool,
    saving: Option<Saving>,
}

/// Draws the next faces of the light probes, `Settings3D::light_probe_faces` of them, and more until every probe has light
/// for the first time. It submits them itself, so everything the world needs has to be in the queue before.
pub fn draw_probes(passes: &mut Passes, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, frame: u32) {
    for (handle, mesh) in &world.meshes {
        let at = handle.0 as usize;
        if passes.gi.meshes.len() <= at {
            passes.gi.meshes.resize(at + 1, Shape::NONE);
        }
        passes.gi.meshes[at] = Shape::of(&**mesh);
    }
    if !is_wanted(world) {
        (passes.gi.field, passes.gi.work) = (None, None);
        return;
    }
    let mut work = passes.gi.work.take().unwrap_or_else(|| Work::new(gpu));
    work.draw(passes, gpu, scene, world, frame);
    ease(&mut passes.gi, gpu);
    passes.gi.work = Some(work);
}

impl Work {
    pub fn new(gpu: &Gpu) -> Self {
        debug_assert_eq!(GATHER_PASS.entry, PASSES[LIGHT].entry);
        Self {
            capture: Capture::new(gpu),
            stages: [LIGHT, SIGHT, PLACE].map(|at| Stage::new(gpu, &PASSES[at])),
            gather: uniform_buffer(gpu, "gather", size_of::<GpuGather>() as u64),
            answers: storage_buffer(gpu, "answers of the probes", (ANSWERS * size_of::<Around>()) as u64),
            asked: [("pages for a probe", 1), ("pages for probes", ANSWERS as u64)]
                .map(|(label, probes)| storage_buffer(gpu, label, probes * u64::from(FACES) * ASKED)),
            copies: vec![],
            probes: vec![],
            far: vec![],
            tiles: Tiles::new(),
            stood: Stood::default(),
            spreads: false,
            made_for: vec![],
            groups: None,
            current: None,
            next: 0,
            looking: true,
            came: 0,
            added: 0,
            seen: Seen::default(),
            faces: 0,
            rests: false,
            calm: 0,
            saved: None,
            new: false,
            unsaved: 0,
            look: false,
            saving: None,
        }
    }

    pub fn left(&self) -> usize {
        self.probes.iter().filter(|probe| probe.looks || probe.left > 0).count()
    }

    /// All probes, those that have to be drawn at least once more, the faces of this frame, and [`Self::steps`].
    pub fn counts(&self) -> [u32; 4] {
        let [left, steps] = if self.rests { [0; 2] } else { [self.left() as u32, self.steps()] };
        [self.probes.len() as u32, left, self.faces, steps]
    }

    /// How often probes are still drawn at most. It falls with each one that is drawn and only rises when something has changed,
    /// so work that comes to an end can be told from work that begins again and again.
    fn steps(&self) -> u32 {
        let each = |probe: &Probe| {
            let looks = (u32::from(probe.moves) + 1) * (u32::from(PATIENCE) + 1) - u32::from(probe.waited);
            let places = if probe.looks { looks } else { 0 };
            (places + u32::from(probe.left)).saturating_sub(probe.asked.into())
        };
        let known: u32 = self.probes.iter().map(each).sum();
        let more = MORE_ROUNDS.saturating_sub(self.added) * self.probes.len() as u32;
        if self.left() > 0 { known + more } else { 0 }
    }

    fn draw(&mut self, passes: &mut Passes, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, frame: u32) {
        let fits = passes.gi.field.is_some() && self.made_for == world.light_probes;
        if !fits {
            self.start(passes, gpu, world);
        }
        self.receive(gpu, passes);
        if self.current.is_none() && self.probes.iter().all(|probe| if probe.asked { probe.answer.is_some() } else { !probe.is_next(self.looking) }) {
            self.end_round(gpu, passes);
        }
        self.look_for_changes(passes, gpu, world);
        let starting = self.fade(passes);

        let faces = world.views.iter().map(|view| view.settings.light_probe_faces).max().unwrap_or(0);
        let faces = if starting { faces * 4 } else { faces };
        (self.faces, self.rests) = (0, faces == 0 || world.views.len() >= SUN_CAMERAS);
        // A mesh that isn't there yet would let the sky in.
        if passes.stream.is_waiting() || self.rests || self.calm < CALM {
            return;
        }
        if let Some(stood) = self.saved.take()
            && keep::content(world, &passes.gi.meshes) != stood
        {
            self.look_again();
        }
        self.save(passes, gpu, world);
        // The answers that are on their way belong into the next file, which waits for them. Whatever is drawn now would too.
        if self.is_due(passes) {
            return;
        }
        let Some(copy) = self.free_copy(gpu) else { return };
        self.copies[copy].spans = self.current.is_some();
        for _ in 0..faces.min((ANSWERS as u32) * FACES) {
            let Some((index, face)) = self.current.take().or_else(|| Some((self.choose(&passes.gi.field.as_ref()?.grids)?, 0))) else { break };
            self.face(passes, gpu, scene, world, frame, (index, face), copy);
            self.current = (face + 1 < FACES).then_some((index, face + 1));
            self.faces += 1;
            self.new = true;
            self.unsaved += 1;
        }
        // The faces of a probe that goes on in the next frame.
        self.capture.submit(gpu);
        let at_once = starting || !passes.gi.eases;
        if let Some(field) = passes.gi.field.as_mut().filter(|_| self.faces > 0) {
            field.behind.new_light(at_once);
        }
        self.send(gpu, copy);
    }

    /// Everything anew, for other volumes than before.
    fn start(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let (grids, left_out) = Grid::all(&world.light_probes);
        if left_out > 0 {
            log_warning!("{left_out} light probe volumes are left out, because all of them together have too many probes.");
        }
        self.made_for.clone_from(&world.light_probes);
        self.probes.clear();
        for (number, grid) in (0u16..).zip(&grids) {
            let probe = Probe {
                grid: number,
                looks: true,
                waited: 0,
                left: ROUNDS,
                moves: MOVES,
                counts: false,
                asked: false,
                answer: None,
                lit: false,
                at: BESIDE,
                light: 0.0,
                change: 0.0,
            };
            self.probes.extend(std::iter::repeat_n(probe, grid.len() as usize));
        }
        self.far.clear();
        self.far.resize(self.probes.len(), UNKNOWN);
        self.look_again();
        passes.gi.generations += 1;
        passes.gi.field = Some(Field::new(gpu, passes.gi.generations, grids));
        self.seen.environment = light_of(&world.environment);
        self.seen.lights.clone_from(&world.lights);
        self.load(passes, gpu, world, false);
    }

    /// All probes look for their places again. Until they have found them the light stays as it is.
    fn look_again(&mut self) {
        self.probes.iter_mut().for_each(Probe::look);
        // Answers about where they stood before mean nothing.
        self.copies.iter_mut().for_each(|copy| copy.probes.clear());
        (self.current, self.next, self.added, self.looking, self.unsaved) = (None, 0, 0, true, 0);
    }

    /// Takes the light of these volumes from its file, if there is one for what shines now. Unfinished light only helps where
    /// there is none at all, so whoever has some asks for one that is `finished`.
    fn load(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D, finished: bool) -> bool {
        let (Some((store, _)), Some(field)) = (&passes.gi.store, &mut passes.gi.field) else { return false };
        let name = keep::name(&world.light_probes, &light_of(&world.environment), &world.lights);
        let Some((places, stood, work)) = store.load(&name).and_then(|file| keep::load(gpu, field, &file, finished)) else {
            return false;
        };
        for (probe, place) in self.probes.iter_mut().zip(places) {
            (probe.looks, probe.left, probe.asked, probe.answer) = (false, 0, false, None);
            (probe.counts, probe.lit, probe.at) = (place.w > 0.0, true, place.truncate());
            probe.change = 0.0;
        }
        for (probe, progress) in self.probes.iter_mut().zip(&work.probes) {
            *probe = Probe::at_progress(probe.grid, progress);
        }
        (self.looking, self.added, self.unsaved) = (work.looking, work.added, 0);
        self.far.fill(UNKNOWN);
        // Answers of before would move probes that are somewhere else now.
        self.copies.iter_mut().for_each(|copy| copy.probes.clear());
        (self.current, self.next) = (None, 0);
        // Nobody has seen anything of a volume that isn't there yet.
        field.behind.new_light(!passes.gi.eases || field.grids.iter().all(|grid| grid.share <= 0.0));
        for grid in &mut field.grids {
            let own = &self.probes[grid.first as usize..][..grid.len() as usize];
            grid.share = if own.iter().all(Probe::has_light) { 1.0 } else { 0.0 };
        }
        (self.saved, self.new) = (Some(stood), !work.probes.is_empty());
        true
    }

    /// Whether unfinished light has to be written now.
    fn is_due(&self, passes: &Passes) -> bool {
        self.unsaved >= passes.gi.piece && self.saving.is_none() && passes.gi.store.is_some()
    }

    /// Keeps the light when all of it is finished and new, and from time to time before.
    fn save(&mut self, passes: &Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let (Some((store, jobs)), Some(field)) = (&passes.gi.store, &passes.gi.field) else { return };
        if let Some(saving) = &mut self.saving {
            if saving.finish(store, jobs) {
                self.saving = None;
            }
            return;
        }
        let finished = self.new && self.probes.iter().all(|probe| !probe.looks && probe.left == 0 && !probe.asked);
        let due = self.is_due(passes) && self.copies.iter().all(|copy| copy.state.load(Ordering::Acquire) == FREE);
        if !finished && !due {
            return;
        }
        let work = match finished {
            true => Unfinished::default(),
            false => {
                Unfinished { looking: self.looking, added: self.added, probes: self.probes.iter().map(Probe::progress).collect() }
            }
        };
        (self.new, self.unsaved) = (!finished, 0);
        let name = keep::name(&world.light_probes, &light_of(&world.environment), &world.lights);
        self.saving = Some(Saving::start(gpu, field, name, keep::content(world, &passes.gi.meshes), work));
    }

    /// The next probe that has to be drawn. It stands beside the last one, because the pages of the sun's shadow are then
    /// mostly there already.
    fn choose(&mut self, grids: &[Grid]) -> Option<u32> {
        let count = self.probes.len() as u32;
        for _ in 0..count {
            let grid = &grids[self.probes[self.next as usize].grid as usize];
            let index = grid.beside(self.next);
            self.next = (self.next + 1) % count;
            let probe = &self.probes[index as usize];
            if probe.is_next(self.looking) && !probe.asked {
                return Some(index);
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn face(
        &mut self,
        passes: &mut Passes,
        gpu: &Gpu,
        scene: &mut SceneResources,
        world: &RenderWorld3D,
        frame: u32,
        (index, face): (u32, u32),
        copy: usize,
    ) {
        let Some(field) = &passes.gi.field else { return };
        let probe = &mut self.probes[index as usize];
        let grid = &field.grids[probe.grid as usize];
        let lit = !self.looking;
        let place = grid.home(index) + probe.at;
        let last = face + 1 == FACES;
        let copy = &mut self.copies[copy];
        let slot = copy.probes.len() as u32;
        if last {
            let gather = GpuGather {
                to_world: rows(&grid.to_world()),
                moved: probe.at.into(),
                first: grid.first,
                counts: grid.counts,
                index,
                cell: grid.cell(index),
                slot,
            };
            gpu.queue.write_buffer(&self.gather, 0, bytemuck::bytes_of(&gather));
            probe.asked = true;
            copy.probes.push(index);
        }
        if self.groups.as_ref().is_none_or(|(made_for, _)| *made_for != field.generation) {
            let own = [
                (2, wgpu::BindingResource::TextureView(&field.light.view)),
                (3, field.sight.as_entire_binding()),
                (4, self.answers.as_entire_binding()),
            ];
            let groups = [0, 1, 2].map(|at| {
                let entries = [(0, self.gather.as_entire_binding()), (1, self.capture.faces.as_entire_binding()), own[at].clone()];
                bind(gpu, "gather", &self.stages[at].layouts[0], &entries)
            });
            self.groups = Some((field.generation, groups));
        }
        let (at, places) = (probe.at, field.places.clone());
        let (stages, groups, [asked, all_asked]) = (&self.stages, &self.groups, &self.asked);
        let mut studio = Studio { gpu, scene, passes, world, frame };
        self.capture.draw(&mut studio, place, face, lit, |encoder, scene, _| {
            let to = u64::from(face) * ASKED;
            encoder.copy_buffer_to_buffer(&scene.counters, u64::from(C_REQUESTS) * 4, asked, to, 4);
            encoder.copy_buffer_to_buffer(&scene.requests, 0, asked, to + 8, PAGES * 8);
            let (true, Some((_, groups))) = (last, groups) else { return };
            encoder.copy_buffer_to_buffer(asked, 0, all_asked, u64::from(slot) * asked.size(), asked.size());
            let mut pass =
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("light probe"), timestamp_writes: None });
            // The bits take an invocation for each word of 8 cells. Without light only the place is asked for.
            for (at, workgroups) in [1, 16, 1].into_iter().enumerate().skip(if lit { 0 } else { 2 }) {
                pass.set_pipeline(&stages[at].pipeline);
                pass.set_bind_group(0, &groups[at], &[]);
                pass.dispatch_workgroups(workgroups, 1, 1);
            }
        });
        if last {
            self.capture.submit(gpu);
        }
        // It goes with the next submission, which is the first that sees the new light.
        if lit && last {
            gpu.queue.write_buffer(&places, u64::from(index) * 16, bytemuck::bytes_of(&at.extend(1.0)));
        }
    }

    /// The place of a copy that nobody waits for. With all of them under way there are no probes in this frame.
    fn free_copy(&mut self, gpu: &Gpu) -> Option<usize> {
        let free = self.copies.iter().position(|copy| copy.state.load(Ordering::Acquire) == FREE);
        free.or_else(|| {
            (self.copies.len() < 4).then(|| {
                self.copies.push(Copy {
                    buffer: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("answers on their way back"),
                        size: self.answers.size() + self.asked[1].size(),
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: Arc::new(AtomicU8::new(FREE)),
                    probes: Vec::with_capacity(ANSWERS),
                    spans: false,
                });
                self.copies.len() - 1
            })
        })
    }

    fn send(&mut self, gpu: &Gpu, copy: usize) {
        let copy = &self.copies[copy];
        if copy.probes.is_empty() {
            return;
        }
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.answers, 0, &copy.buffer, 0, self.answers.size());
        encoder.copy_buffer_to_buffer(&self.asked[1], 0, &copy.buffer, self.answers.size(), self.asked[1].size());
        gpu.queue.submit([encoder.finish()]);
        copy.state.store(MAPPING, Ordering::Release);
        let state = copy.state.clone();
        copy.buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            state.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
    }

    /// Takes in what is known of the probes that were drawn, and asks for the pages that they missed.
    fn receive(&mut self, gpu: &Gpu, passes: &mut Passes) {
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        for copy in &mut self.copies {
            let state = copy.state.load(Ordering::Acquire);
            if state == FREE || state == MAPPING {
                continue;
            }
            if state == READY {
                if let Ok(bytes) = copy.buffer.get_mapped_range(..) {
                    let (answers, asked) = bytes.split_at(self.answers.size() as usize);
                    let answers: &[Around] = bytemuck::cast_slice(answers);
                    let asked: &[[u32; 2]] = bytemuck::cast_slice(asked);
                    let of_probe = asked.chunks_exact(asked.len() / ANSWERS);
                    let mut any = false;
                    for ((index, around), asked) in copy.probes.iter().zip(answers).zip(of_probe) {
                        let mut coarse = false;
                        for face in asked.chunks_exact(asked.len() / FACES as usize) {
                            let count = face[0][0].min(PAGES as u32) as usize;
                            coarse |= count > 0;
                            passes.stream.want(&face[1..][..count]);
                        }
                        any |= coarse;
                        self.far[*index as usize] = around.far;
                        self.probes[*index as usize].answer = Some(Answer { around: *around, coarse, unsure: false, spans: false });
                    }
                    for (at, index) in copy.probes.iter().enumerate() {
                        if let Some(answer) = &mut self.probes[*index as usize].answer {
                            (answer.unsure, answer.spans) = (any, copy.spans && at == 0);
                        }
                    }
                }
                copy.buffer.unmap();
            } else {
                copy.probes.iter().for_each(|index| self.probes[*index as usize].asked = false);
            }
            copy.probes.clear();
            copy.state.store(FREE, Ordering::Release);
        }
    }

    /// Moves probes out of walls, and lets those count that can stay. All of a round at once and in their order, so that every
    /// start of a scene goes the same way.
    fn end_round(&mut self, gpu: &Gpu, passes: &Passes) {
        let Some(field) = &passes.gi.field else { return };
        let looking = self.looking;
        let came = passes.stream.came();
        let moving = passes.stream.is_reading() || came != self.came;
        self.came = came;
        // The first place of a probe is only found from what is all there. A probe that nobody missed a page beside has seen
        // that, whatever the others of its round saw, and need not look again. Later, when a door opens, waiting would take
        // too long.
        let missed = moving || self.probes.iter().any(|probe| probe.answer.is_some_and(|answer| answer.coarse));
        let mut drawn = vec![];
        for (index, probe) in (0u64..).zip(&mut self.probes) {
            let Some(answer) = probe.answer.take() else { continue };
            probe.asked = false;
            drawn.push(index as u32);
            if looking && answer.looks_again(probe.lit, missed) && probe.waited < PATIENCE {
                probe.waited += 1;
                continue;
            }
            let spacing = field.grids[probe.grid as usize].step.min_element();
            let verdict = judge(&answer.around, probe.at, spacing, probe.moves > 0);
            match verdict {
                Verdict::Stays if looking => (probe.looks, probe.counts) = (false, true),
                Verdict::Stays => {
                    (probe.left, probe.lit) = (probe.left.saturating_sub(1), true);
                    (probe.light, probe.change) = (answer.around.light, (answer.around.light - probe.light).abs());
                }
                Verdict::Moves(to) => {
                    (probe.at, probe.moves, probe.looks) = (to, probe.moves - 1, true);
                    (probe.waited, probe.left) = (0, ROUNDS);
                }
                Verdict::Off => (probe.looks, probe.left) = (false, 0),
            }
            // While it looks around, its light is still the one from where it stood.
            if probe.counts && (verdict == Verdict::Off || !looking && verdict != Verdict::Stays) {
                probe.counts = false;
                gpu.queue.write_buffer(&field.places, index * 16, bytemuck::bytes_of(&probe.at.extend(0.0)));
            }
        }
        (self.next, self.looking) = (0, self.probes.iter().any(|probe| probe.looks));
        if self.spreads && !looking && self.added < MORE_ROUNDS {
            self.spread(&field.grids, &drawn);
        }
        self.go_on();
    }

    /// When something moves only the probes that see it are drawn again. Where their light changes, those beside them see
    /// other light too, although they may not see the thing.
    fn spread(&mut self, grids: &[Grid], drawn: &[u32]) {
        let most = self.brightest();
        let mut any = false;
        for index in drawn.iter().copied() {
            let probe = &self.probes[index as usize];
            if !is_unsettled(probe, most) {
                continue;
            }
            let own = &grids[probe.grid as usize];
            let place = own.home(index);
            let others = grids.iter().filter(|grid| grid.first != own.first).filter_map(|grid| grid.nearest(place));
            for beside in own.around(index).chain(others) {
                let beside = &mut self.probes[beside as usize];
                if beside.counts && !beside.looks && beside.left == 0 {
                    (beside.left, any) = (1, true);
                }
            }
        }
        self.added += u32::from(any);
    }

    fn brightest(&self) -> f32 {
        self.probes.iter().filter(|probe| probe.counts).map(|probe| probe.light).fold(0.0, f32::max)
    }

    /// Another round for the probes whose light still changes, once all have had theirs. In a white room that has just been
    /// shut a tenth of the light is left after four bounces.
    fn go_on(&mut self) {
        if self.added >= MORE_ROUNDS || self.probes.iter().any(|probe| probe.looks || probe.left > 0) {
            return;
        }
        let most = self.brightest();
        let mut any = false;
        for probe in &mut self.probes {
            if is_unsettled(probe, most) {
                (probe.left, any) = (1, true);
            }
        }
        self.added += u32::from(any);
        self.spreads &= any;
    }

    /// The things that aren't what they were. `None` means that nobody knows, and that it may be any of them.
    fn movers(&mut self, world: &RenderWorld3D, shapes: &[Shape]) -> Option<Vec<Ball>> {
        let known = self.stood.is_known();
        if world.only_marks || world.moved.is_empty() && (!known || world.instances.len() == self.stood.len()) {
            return Some(vec![]);
        }
        known.then(|| self.stood.changes(world, shapes))
    }

    /// Draws probes again when the light or what stands around them is no longer what they saw. Other light is seen by all of
    /// them, and a thing that moves by some.
    fn look_for_changes(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let meshes = passes.stream.loaded();
        self.calm = if self.seen.meshes == meshes { self.calm.saturating_add(1) } else { 0 };
        let movers = self.movers(world, &passes.gi.meshes);
        // While a scene loads all of it is new in every frame, and all probes are drawn once it is there.
        if self.calm < CALM {
            self.stood.forget();
        } else if !self.stood.is_known() {
            self.stood.learn(world, &passes.gi.meshes);
        }
        let seen = &mut self.seen;
        let environment = light_of(&world.environment);
        let other_place = movers.as_ref().is_none_or(|movers| !movers.is_empty());
        let changed = seen.environment != environment || seen.lights != world.lights || seen.meshes != meshes || other_place;
        if !changed {
            // Only once the light rests, or a sun that moves would ask for a file in every frame.
            if std::mem::take(&mut self.look) {
                self.load(passes, gpu, world, true);
            }
            return;
        }
        let other_light = seen.environment != environment || seen.lights != world.lights;
        let new_meshes = seen.meshes != meshes;
        (seen.environment, seen.meshes) = (environment, meshes);
        seen.lights.clone_from(&world.lights);
        // While a scene is loaded everything in it is new. When all of it is there it is compared with the file.
        if !other_light && self.saved.is_some() {
            return;
        }
        (self.added, self.unsaved) = (0, 0);
        self.look |= other_light;
        self.saved = None;
        if new_meshes {
            return self.look_again();
        }
        self.spreads |= other_place;
        let Some(field) = &passes.gi.field else { return };
        let mut from = (u16::MAX, Mat4::IDENTITY);
        for (index, probe) in (0u32..).zip(&mut self.probes) {
            let other_place = other_place
                && movers.as_ref().is_none_or(|movers| {
                    let grid = &field.grids[probe.grid as usize];
                    if from.0 != probe.grid {
                        from = (probe.grid, grid.to_world());
                    }
                    let home = from.1.transform_point3(Vec3::from(grid.cell(index).map(|c| c as f32)));
                    movers.iter().any(|ball| self.tiles.see(&self.far[index as usize], home + probe.at, *ball))
                });
            if !other_place && !other_light {
                continue;
            }
            // One that is looking goes on with it, or it would never be done while something moves in every frame.
            if other_place && !probe.looks {
                probe.moves = MOVES;
                if !probe.counts {
                    probe.at = BESIDE;
                }
            }
            if probe.counts || other_place {
                probe.left = ROUNDS;
            }
        }
    }

    /// Lets the volumes in whose probes all have light. Says whether there is one that hasn't.
    fn fade(&self, passes: &mut Passes) -> bool {
        let Some(field) = &mut passes.gi.field else { return false };
        let mut starting = false;
        for (number, grid) in field.grids.iter_mut().enumerate() {
            let own = &self.probes[grid.first as usize..][..grid.len() as usize];
            debug_assert!(own.iter().all(|p| p.grid as usize == number));
            if grid.share > 0.0 || own.iter().all(Probe::has_light) {
                grid.share = (grid.share + 1.0 / FADE).min(1.0);
            } else {
                starting = true;
            }
        }
        starting
    }
}

/// The part of the surroundings that probes see. Fog and what is done with the finished picture is none of it.
pub fn light_of(all: &GpuEnvironment) -> GpuEnvironment {
    let GpuEnvironment { sun_direction, sun_cos_radius, sun_color, sky_intensity, ambient, gi_intensity, flags, .. } = *all;
    let default = GpuEnvironment::default();
    GpuEnvironment { sun_direction, sun_cos_radius, sun_color, sky_intensity, ambient, gi_intensity, flags, ..default }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn around(backs: f32, back: f32, front: f32) -> Around {
        Around { backs, back, front, to_back: [1.0, 0.0, 0.0], to_front: [0.0, -1.0, 0.0], ..Zeroable::zeroed() }
    }

    #[test]
    fn a_probe_leaves_a_wall_or_is_switched_off() {
        // In the middle of a wall of 25 cm.
        assert_eq!(judge(&around(1.0, 0.125, 9.0), Vec3::ZERO, 1.0, true), Verdict::Moves(Vec3::X * 0.325));
        // Too deep to get out with much room, and then too deep to get out at all.
        assert_eq!(judge(&around(1.0, 0.36, 9.0), Vec3::ZERO, 1.0, true), Verdict::Moves(Vec3::X * (0.36 + 0.2 * 0.25)));
        assert_eq!(judge(&around(1.0, 0.45, 9.0), Vec3::ZERO, 1.0, true), Verdict::Off);
        assert_eq!(judge(&around(1.0, 0.1, 9.0), Vec3::ZERO, 1.0, false), Verdict::Off);
        // A quarter may be the back of something small.
        assert_eq!(judge(&around(0.2, 0.1, 9.0), Vec3::ZERO, 1.0, true), Verdict::Stays);
        // Too near to the floor.
        assert_eq!(judge(&around(0.0, 9.0, 0.05), Vec3::ZERO, 1.0, true), Verdict::Moves(Vec3::Y * 0.15));
        assert_eq!(judge(&around(0.0, 9.0, 0.05), Vec3::ZERO, 1.0, false), Verdict::Stays);
        assert_eq!(judge(&around(0.0, 9.0, 0.01), Vec3::ZERO, 1.0, false), Verdict::Off);
    }

    #[test]
    fn a_page_missed_elsewhere_makes_no_probe_look_again() {
        let clean = Answer { around: around(0.0, 9.0, 9.0), coarse: false, unsure: false, spans: false };
        assert!(!clean.looks_again(false, true));
        // Beside one that missed a page, and in frames of which only the last is known.
        let beside = Answer { unsure: true, ..clean };
        let spans = Answer { spans: true, ..clean };
        assert!(beside.looks_again(false, true) && !beside.looks_again(true, true));
        assert!(spans.looks_again(false, true) && !spans.looks_again(false, false) && !spans.looks_again(true, true));
        let coarse = Answer { coarse: true, ..clean };
        assert!(coarse.looks_again(false, true) && coarse.looks_again(true, true));
    }

    #[test]
    fn a_probe_goes_on_where_it_was() {
        let answer = Answer { around: around(0.1, 2.0, 3.0), coarse: false, unsure: true, spans: false };
        let probe = Probe {
            grid: 2,
            looks: true,
            waited: 3,
            left: 2,
            moves: 1,
            counts: false,
            asked: true,
            answer: Some(answer),
            lit: true,
            at: Vec3::new(0.1, 0.2, 0.3),
            light: 5.0,
            change: 0.5,
        };
        let again = |probe: &Probe| format!("{:?}", Probe::at_progress(2, &probe.progress()));
        assert_eq!(again(&probe), format!("{probe:?}"));
        let answer = Answer { coarse: true, unsure: false, spans: true, ..answer };
        let other = Probe { looks: false, counts: true, answer: Some(answer), lit: false, ..probe };
        assert_eq!(again(&other), format!("{other:?}"));
        // Nobody will ever get an answer that was on its way when the program ended, so it is drawn again.
        let waits = Probe { answer: None, ..probe };
        assert_eq!(again(&waits), format!("{:?}", Probe { asked: false, ..waits }));
    }

    #[test]
    fn a_darker_picture_is_no_reason_to_draw_probes_again() {
        let world = GpuEnvironment { sky_intensity: 2.0, ..Default::default() };
        let looks = GpuEnvironment { exposure_bias: 1.0, tone_map: 2, fog_density: 0.1, ..world };
        assert_eq!(light_of(&looks), light_of(&world));
        assert_ne!(light_of(&GpuEnvironment { sky_intensity: 1.0, ..world }), light_of(&world));
    }
}
