//! Optional readback for skipped grove clusters. Uses the production
//! cell rasterizer, with a separate scratch depth and cell ID per pixel.
use super::*;
use crate::renderer::Late;
use crate::resources::storage_buffer;
use std::sync::atomic::Ordering;

const BYTES: u64 = (4 + 2 * 32768 + 6) * 4;

pub(crate) fn checking(world: &crate::RenderWorld3D) -> bool {
    let start = crate::trial::GROVE_CHECK.get();
    start > 0.0 && world.seconds >= f64::from(start)
}

pub(super) fn active(ctx: &FrameContext<'_>) -> bool {
    checking(ctx.world) && crate::trial::GROVE_PERIOD.on() && crate::trial::GROVE_FIRST.on()
        && !ctx.targets.capture && ctx.world.views.len() == 1 && ctx.view.settings.vegetation.is_some()
        && ctx.view.settings.occlusion_culling && !ctx.view.freeze_culling
}

pub(super) struct Check {
    shader: Variant,
    scratch: horizon_gpu::Buffer,
    group: horizon_gpu::BindGroup,
    read: Late,
    size: [u32; 2],
    frame: u32,
    seconds: f64,
    generation: u64,
}

impl Check {
    pub(super) fn new(ctx: &FrameContext<'_>) -> Self {
        let gpu = ctx.gpu;
        let shader = Variant::new(gpu, 3);
        let size = ctx.targets.size;
        let bytes = BYTES + u64::from(size[0]) * u64::from(size[1]) * 8;
        let scratch = storage_buffer(gpu, "skipped grove depth", bytes);
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("grove check"), layout: &shader.layouts[2],
            entries: &[
                horizon_gpu::BindGroupEntry { binding: 0, resource: scratch.as_entire_binding() },
                horizon_gpu::BindGroupEntry { binding: 1, resource: horizon_gpu::BindingResource::TextureView(&ctx.targets.visibility.view) },
            ],
        });
        Self { shader, scratch, group, read: Late::new(gpu, "grove holes", BYTES), size, frame: 0, seconds: 0.0, generation: ctx.targets.generation() }
    }

    pub(super) fn test(&mut self, ctx: &mut FrameContext<'_>, params: &Params, cutouts: &Cutouts) {
        if self.size != ctx.targets.size || self.generation != ctx.targets.generation() { *self = Self::new(ctx); }
        self.shader.update(ctx, params, cutouts);
        self.frame = ctx.frame;
        self.seconds = ctx.world.seconds;
        ctx.encoder.clear_buffer(&self.scratch, 0, None);
        self.dispatch(ctx, params, false);
    }

    fn dispatch(&self, ctx: &mut FrameContext<'_>, params: &Params, compare: bool) {
        let shader = &self.shader;
        let view = &shader.views[ctx.view_index].as_ref().unwrap().1;
        let pass = ctx.encoder.compute("grove readback");
        pass.set_pipeline(if compare { shader.secondary.as_ref().unwrap() } else { &shader.pipeline });
        pass.set_bind_group(1, &shader.geometry.as_ref().unwrap().1, &[]);
        pass.set_bind_group(2, &self.group, &[]);
        pass.set_bind_group(3, &shader.maps.as_ref().unwrap().1, &[]);
        let audit = crate::trial::GROVE_AUDIT.on();
        if !compare && audit {
            pass.set_bind_group(0, view, &[params.offset(0, Occlusion::First, 0)]);
            pass.dispatch_workgroups(128, horizon_nanite::gpu::VISIBLE_CAP.div_ceil(128), 1);
        }
        let stage = if compare && audit { Occlusion::First } else { Occlusion::Second };
        for phase in 0..if compare { 1 } else { 2 } {
            pass.set_bind_group(0, view, &[params.offset(0, stage, phase)]);
            if compare {
                pass.dispatch_workgroups(self.size[0].div_ceil(8), self.size[1].div_ceil(8), 1);
            } else {
                pass.dispatch_workgroups_indirect(&ctx.scene.frame_args, offset_of!(GpuFrameArgs, occluded_instances) as u64);
            }
        }
    }
}

impl Software {
    pub(crate) fn compare_check(&self, ctx: &mut FrameContext<'_>) {
        let Some(check) = &self.check else { return };
        if !active(ctx) || check.frame != ctx.frame { return; }
        check.dispatch(ctx, &self.params, true);
        ctx.encoder.copy_buffer_to_buffer(&check.scratch, 0, &check.read.buffer, 0, BYTES);
        check.read.state.store(Late::RECORDED, Ordering::Release);
    }

    pub(crate) fn finish_check(&mut self, gpu: &Gpu) {
        let Some(check) = &self.check else { return };
        if check.read.state() == Late::RECORDED {
            check.read.map();
            if gpu.device.poll(horizon_gpu::PollType::wait_indefinitely()).is_err() { return; }
            let _ = check.read.take(|data| {
                let words: &[u32] = bytemuck::cast_slice(data);
                if crate::trial::GROVE_AUDIT.on() {
                    let samples = &words[words.len() - 6..];
                    let visible = (samples[2] + samples[5]).max(1) as f64;
                    for (index, counts) in samples.chunks_exact(3).enumerate() {
                        eprintln!("Brick pixels {} {:.6} pass {} tested {} plots {} visible {} tests/visible {:.3} plots/visible {:.3}",
                            check.frame, check.seconds, index + 1, counts[0], counts[1], counts[2],
                            f64::from(counts[0]) / visible, f64::from(counts[1]) / visible);
                    }
                }
                let hits = words[2] as usize;
                let points = &words[4..4 + hits.min(32768) * 2];
                if let Some(folder) = std::env::var_os("HORIZON_GROVE_HITS") {
                    // The stamp identifies the submission, including retries of the same film frame.
                    let path = std::path::Path::new(&folder).join(format!("hits_{}.bin", check.frame));
                    if let Err(e) = std::fs::write(&path, bytemuck::cast_slice(points)) {
                        eprintln!("Could not save grove hits at {}: {e}", path.display());
                    }
                }
                let (classes, exposed) = split(points);
                let (largest, cells) = holes(&exposed, check.size[0]);
                eprintln!("Grove check {} {:.6} skipped {} passed {} pixels {} largest {} cells {} overflow {} truncated {} open {} far {} near {}",
                    check.frame, check.seconds, words[0], words[1], hits, largest, cells, words[3], hits > 32768, classes[0], classes[1], classes[2]);
            });
        }
        if !crate::trial::GROVE_CHECK.on() { self.check = None; }
    }
}

fn split(points: &[u32]) -> ([u32; 3], Vec<u32>) {
    let mut classes = [0; 3];
    let mut exposed = Vec::new();
    for pair in points.chunks_exact(2) {
        let class = (pair[0] >> 30) as usize;
        // Keep the existing gate: every non-plant winner counts as exposed.
        classes[if class == 3 { 0 } else { class }] += 1;
        if class != 2 { exposed.extend([pair[0] & 0x3fff_ffff, pair[1]]); }
    }
    (classes, exposed)
}

#[test]
fn grove_check_counts_solid_receivers_as_exposed() {
    let (counts, exposed) = split(&[7, 1, 3 << 30 | 10, 2]);
    assert_eq!(counts, [2, 0, 0]);
    assert_eq!(exposed, [7, 1, 10, 2]);
}

#[test]
fn grove_check_excludes_near_foliage_before_joining_patches() {
    let (classes, exposed) = split(&[1, 10, (2 << 30) | 2, 11, (1 << 30) | 3, 12]);
    assert_eq!(classes, [1, 1, 1]);
    assert_eq!(holes(&exposed, 5), (1, 1));
}

// Components include diagonal neighbours. Count distinct winning cells
// in each component, not just its width in pixels.
fn holes(points: &[u32], width: u32) -> (usize, usize) {
    use std::collections::{HashMap, HashSet};
    let mut remaining: HashMap<_, _> = points.chunks_exact(2)
        .map(|p| (((p[0] % width) as i32, (p[0] / width) as i32), p[1])).collect();
    let mut largest = 0;
    let mut cells = 0;
    let mut stack = Vec::new();
    let mut owners = HashSet::new();
    for p in points.chunks_exact(2) {
        stack.push(((p[0] % width) as i32, (p[0] / width) as i32));
        owners.clear();
        let mut n = 0;
        while let Some((x,y)) = stack.pop() {
            if let Some(cell) = remaining.remove(&(x,y)) {
                n += 1;
                owners.insert(cell);
                for i in x-1..=x+1 {
                    for j in y-1..=y+1 { stack.push((i,j)); }
                }
            }
        }
        largest = largest.max(n);
        cells = cells.max(owners.len());
    }
    (largest, cells)
}

#[test]
fn grove_check_counts_cells_in_a_connected_hole_without_wrapping_rows() {
    assert_eq!(holes(&[], 4), (0, 0));
    assert_eq!(holes(&[3,1, 4,2], 4), (1, 1));
    assert_eq!(holes(&[0,1, 5,1, 6,2, 12,3], 4), (3, 2));
}
