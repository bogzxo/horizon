//! Which probe is drawn next, and where it stands.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use horizon_core::log_warning;
use horizon_nanite::gpu::{GpuEnvironment, GpuLight};

use super::ease::ease;
use super::grid::{Grid, rows};
use super::keep::{self, Saving};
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
struct Around {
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

#[derive(Clone, Copy, Debug)]
struct Probe {
    /// The volume it belongs to.
    grid: u16,
    /// Times it will be drawn again.
    left: u8,
    moves: u8,
    counts: bool,
    /// It has been drawn, and nobody knows yet whether it can stay.
    asked: bool,
    moved: Vec3,
    /// What it had around it the last time, and how far that was from the time before.
    light: f32,
    change: f32,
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
    copies: Vec<Copy>,
    probes: Vec<Probe>,
    made_for: Vec<LightProbeVolume>,
    /// The generation of the field that the groups belong to.
    groups: Option<(u64, [wgpu::BindGroup; 3])>,
    /// The probe whose faces are being drawn, and the next of them.
    current: Option<(u32, u32)>,
    /// Counts up through the probes.
    next: u32,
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
            passes.gi.meshes.resize(at + 1, 0);
        }
        passes.gi.meshes[at] = keep::mesh_name(&**mesh);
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
            copies: vec![],
            probes: vec![],
            made_for: vec![],
            groups: None,
            current: None,
            next: 0,
            added: 0,
            seen: Seen::default(),
            faces: 0,
            rests: false,
            calm: 0,
            saved: None,
            new: false,
            look: false,
            saving: None,
        }
    }

    pub fn left(&self) -> usize {
        self.probes.iter().filter(|probe| probe.left > 0).count()
    }

    pub fn counts(&self) -> [u32; 3] {
        [self.probes.len() as u32, if self.rests { 0 } else { self.left() as u32 }, self.faces]
    }

    fn draw(&mut self, passes: &mut Passes, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, frame: u32) {
        let fits = passes.gi.field.is_some() && self.made_for == world.light_probes;
        if !fits {
            self.start(passes, gpu, world);
        }
        self.receive(gpu, passes);
        self.go_on();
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
            self.probes.iter_mut().for_each(|probe| (probe.left, probe.moves) = (ROUNDS, MOVES));
        }
        self.save(passes, gpu, world);
        let Some(copy) = self.free_copy(gpu) else { return };
        for _ in 0..faces.min((ANSWERS as u32) * FACES) {
            let Some((index, face)) = self.current.take().or_else(|| Some((self.choose(&passes.gi.field.as_ref()?.grids)?, 0))) else { break };
            self.face(passes, gpu, scene, world, frame, (index, face), copy);
            self.current = (face + 1 < FACES).then_some((index, face + 1));
            self.faces += 1;
            self.new = true;
        }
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
            let probe = Probe { grid: number, left: ROUNDS, moves: MOVES, counts: false, asked: false, moved: Vec3::ZERO, light: 0.0, change: 0.0 };
            self.probes.extend(std::iter::repeat_n(probe, grid.len() as usize));
        }
        // Answers about the old ones mean nothing.
        self.copies.iter_mut().for_each(|copy| copy.probes.clear());
        (self.current, self.next, self.added) = (None, 0, 0);
        passes.gi.generations += 1;
        passes.gi.field = Some(Field::new(gpu, passes.gi.generations, grids));
        self.seen.environment = light_of(&world.environment);
        self.seen.lights.clone_from(&world.lights);
        self.load(passes, gpu, world);
    }

    /// Takes the light of these volumes from its file, if there is one for what shines now.
    fn load(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) -> bool {
        let (Some((store, _)), Some(field)) = (&passes.gi.store, &mut passes.gi.field) else { return false };
        let name = keep::name(&world.light_probes, &light_of(&world.environment), &world.lights);
        let Some((places, stood)) = store.load(&name).and_then(|file| keep::load(gpu, field, &file)) else { return false };
        for (probe, place) in self.probes.iter_mut().zip(places) {
            (probe.left, probe.asked, probe.counts, probe.moved) = (0, false, place.w > 0.0, place.truncate());
            probe.change = 0.0;
        }
        // Answers of before would move probes that are somewhere else now.
        self.copies.iter_mut().for_each(|copy| copy.probes.clear());
        self.current = None;
        // Nobody has seen anything of a volume that isn't there yet.
        field.behind.new_light(!passes.gi.eases || field.grids.iter().all(|grid| grid.share <= 0.0));
        field.grids.iter_mut().for_each(|grid| grid.share = 1.0);
        (self.saved, self.new) = (Some(stood), false);
        true
    }

    /// Keeps the light when all of it is finished and new.
    fn save(&mut self, passes: &Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let (Some((store, jobs)), Some(field)) = (&passes.gi.store, &passes.gi.field) else { return };
        if let Some(saving) = &mut self.saving {
            if saving.finish(store, jobs) {
                self.saving = None;
            }
        } else if self.new && self.probes.iter().all(|probe| probe.left == 0 && !probe.asked) {
            self.new = false;
            let name = keep::name(&world.light_probes, &light_of(&world.environment), &world.lights);
            self.saving = Some(Saving::start(gpu, field, name, keep::content(world, &passes.gi.meshes)));
        }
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
            if probe.left > 0 && !probe.asked {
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
        let place = grid.home(index) + probe.moved;
        let last = face + 1 == FACES;
        if last {
            let gather = GpuGather {
                to_world: rows(&grid.to_world()),
                moved: probe.moved.into(),
                first: grid.first,
                counts: grid.counts,
                index,
                cell: grid.cell(index),
                slot: self.copies[copy].probes.len() as u32,
            };
            gpu.queue.write_buffer(&self.gather, 0, bytemuck::bytes_of(&gather));
            probe.asked = true;
            self.copies[copy].probes.push(index);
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
        let (stages, groups) = (&self.stages, &self.groups);
        let mut studio = Studio { gpu, scene, passes, world, frame };
        self.capture.draw(&mut studio, place, face, |encoder, _| {
            let (true, Some((_, groups))) = (last, groups) else { return };
            let mut pass =
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("light probe"), timestamp_writes: None });
            // The bits take an invocation for each word of 8 cells.
            for (at, workgroups) in [1, 16, 1].into_iter().enumerate() {
                pass.set_pipeline(&stages[at].pipeline);
                pass.set_bind_group(0, &groups[at], &[]);
                pass.dispatch_workgroups(workgroups, 1, 1);
            }
        });
    }

    /// The place of a copy that nobody waits for. With all of them under way there are no probes in this frame.
    fn free_copy(&mut self, gpu: &Gpu) -> Option<usize> {
        let free = self.copies.iter().position(|copy| copy.state.load(Ordering::Acquire) == FREE);
        free.or_else(|| {
            (self.copies.len() < 4).then(|| {
                self.copies.push(Copy {
                    buffer: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("answers on their way back"),
                        size: self.answers.size(),
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: Arc::new(AtomicU8::new(FREE)),
                    probes: Vec::with_capacity(ANSWERS),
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
        gpu.queue.submit([encoder.finish()]);
        copy.state.store(MAPPING, Ordering::Release);
        let state = copy.state.clone();
        copy.buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            state.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
    }

    /// Moves probes out of walls, and lets those count that can stay.
    fn receive(&mut self, gpu: &Gpu, passes: &Passes) {
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        let Some(field) = &passes.gi.field else { return };
        for copy in &mut self.copies {
            let state = copy.state.load(Ordering::Acquire);
            if state == FREE || state == MAPPING {
                continue;
            }
            if state == READY {
                if let Ok(bytes) = copy.buffer.get_mapped_range(..) {
                    let answers: &[Around] = bytemuck::cast_slice(&bytes);
                    for (index, around) in copy.probes.iter().zip(answers) {
                        let probe = &mut self.probes[*index as usize];
                        probe.asked = false;
                        let spacing = field.grids[probe.grid as usize].step.min_element();
                        let counts = match judge(around, probe.moved, spacing, probe.moves > 0) {
                            Verdict::Stays => {
                                probe.left = probe.left.saturating_sub(1);
                                (probe.light, probe.change) = (around.light, (around.light - probe.light).abs());
                                true
                            }
                            Verdict::Moves(to) => {
                                (probe.moved, probe.moves) = (to, probe.moves - 1);
                                false
                            }
                            Verdict::Off => {
                                probe.left = 0;
                                false
                            }
                        };
                        if counts || probe.counts {
                            let word = probe.moved.extend(if counts { 1.0 } else { 0.0 });
                            gpu.queue.write_buffer(&field.places, u64::from(*index) * 16, bytemuck::bytes_of(&word));
                        }
                        probe.counts = counts;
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

    /// Another round for the probes whose light still changes, once all have had theirs. In a white room that has just been
    /// shut a tenth of the light is left after four bounces.
    fn go_on(&mut self) {
        if self.added >= MORE_ROUNDS || self.probes.iter().any(|probe| probe.left > 0 || probe.asked) {
            return;
        }
        let most = self.probes.iter().filter(|probe| probe.counts).map(|probe| probe.light).fold(0.0, f32::max);
        let mut any = false;
        for probe in &mut self.probes {
            if is_unsettled(probe, most) {
                (probe.left, any) = (1, true);
            }
        }
        self.added += u32::from(any);
    }

    /// Draws all probes again when the light or what stands around them is no longer what they saw.
    fn look_for_changes(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let meshes = passes.stream.loaded();
        self.calm = if self.seen.meshes == meshes { self.calm.saturating_add(1) } else { 0 };
        let seen = &mut self.seen;
        let environment = light_of(&world.environment);
        let changed = seen.environment != environment
            || seen.lights != world.lights
            || seen.meshes != meshes
            || !world.moved.is_empty();
        if !changed {
            // Only once the light rests, or a sun that moves would ask for a file in every frame.
            if std::mem::take(&mut self.look) {
                self.load(passes, gpu, world);
            }
            return;
        }
        let other_light = seen.environment != environment || seen.lights != world.lights;
        let other_place = seen.meshes != meshes || !world.moved.is_empty();
        (seen.environment, seen.meshes) = (environment, meshes);
        seen.lights.clone_from(&world.lights);
        // While a scene is loaded everything in it is new. When all of it is there it is compared with the file.
        if !other_light && self.saved.is_some() {
            return;
        }
        self.added = 0;
        self.look |= other_light;
        self.saved = None;
        for probe in &mut self.probes {
            if other_place {
                probe.moves = MOVES;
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
            if grid.share > 0.0 || own.iter().all(|p| !p.asked && (p.left < ROUNDS || p.counts)) {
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
    fn a_darker_picture_is_no_reason_to_draw_probes_again() {
        let world = GpuEnvironment { sky_intensity: 2.0, ..Default::default() };
        let looks = GpuEnvironment { exposure_bias: 1.0, tone_map: 2, fog_density: 0.1, ..world };
        assert_eq!(light_of(&looks), light_of(&world));
        assert_ne!(light_of(&GpuEnvironment { sky_intensity: 1.0, ..world }), light_of(&world));
    }
}
