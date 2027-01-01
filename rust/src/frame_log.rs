//! Every frame of a run as a line in a table, `HORIZON_FRAME_LOG=frames.csv`, and what was special about a slow one for the
//! log, `HORIZON_LOG_SLOW=12`. A run without either only asks whether they are on.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::core::diagnostics::{FrameHook, FrameReport, FrameStage};
use crate::graphics::made::{self, Made};
use crate::graphics::pipeline_store::compiled;
#[cfg(feature = "nanite")]
use crate::render3d::{Culled3D, CullingCounts, LightCount, ShadowCulling};

/// What the host knows of a frame besides its times.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Happened {
    /// Seconds that the game went on by.
    pub(crate) step: f64,
    /// Seconds that the picture shows the world later than that.
    pub(crate) later: f64,
    /// Steps of the physics.
    pub(crate) ticks: usize,
    pub(crate) update_us: [u32; 9],
    pub(crate) made: Made,
    /// Compiled since the frame before, on any thread. One that the frame waits for can take seconds.
    pub(crate) pipelines: u32,
    pub(crate) pages_resident: u32,
    pub(crate) pages_missing: u32,
    /// Shadows may still get finer or appear.
    pub(crate) shadows_waiting: bool,
    pub(crate) shadow_pages_drawn: u32,
    pub(crate) shadow_geometry_missing: u32,
    pub(crate) forest_cut: u32,
    pub(crate) triangles: u32,
    pub(crate) overflow: u32,
    pub(crate) shadow_overflow: u32,
    pub(crate) clusters: u32,
    pub(crate) brick_triangles: u32,
    pub(crate) vegetation: [u32; 3],
    pub(crate) water: [u32; 5],
    pub(crate) probe_faces: u32,
    /// The card's part of a frame two or three before this one, 0 when nobody measures it.
    pub(crate) card_ms: f32,
}

/// Rows that are made room for, so that the table seldom has to move while the game runs. Ten minutes at 165 a second.
const ROOM: usize = 100_000;

type Timings = Vec<(usize, Vec<(&'static str, f32)>)>;

pub(crate) struct FrameLog {
    path: Option<PathBuf>,
    before: Made,
    compiled: u32,
    watches: bool,
    rows: Arc<Rows>,
    passes: Timings,
    parts: Option<Timings>,
    #[cfg(feature = "nanite")]
    culling: Vec<(usize, Culled3D, f32)>,
    #[cfg(feature = "nanite")]
    light_counts: Vec<LightCount>,
}

#[derive(Default)]
struct Rows(Mutex<(Happened, Vec<(FrameReport, Happened)>)>);

impl FrameHook for Rows {
    fn on_frame(&self, report: &FrameReport) {
        let (happened, rows) = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rows.push((*report, std::mem::take(happened)));
    }
}

impl FrameLog {
    pub(crate) fn new(path: Option<PathBuf>, time_steps: bool) -> Self {
        Self {
            parts: (time_steps && path.is_some()).then(Vec::new),
            path,
            before: Made::default(),
            compiled: 0,
            watches: false,
            rows: Arc::default(),
            passes: vec![],
            #[cfg(feature = "nanite")]
            culling: vec![],
            #[cfg(feature = "nanite")]
            light_counts: vec![],
        }
    }

    /// The other half of it, for the profiler, if there is a table to write.
    pub(crate) fn hook(&self) -> Option<Arc<dyn FrameHook>> {
        self.path.as_ref()?;
        self.rows.0.lock().unwrap_or_else(PoisonError::into_inner).1.reserve(ROOM);
        Some(self.rows.clone())
    }

    /// Whether anybody wants to know. `slow_ms` is what makes a frame slow, 0 for nothing.
    pub(crate) fn is_on(&mut self, slow_ms: f64) -> bool {
        let on = self.path.is_some() || slow_ms > 0.0;
        if std::mem::replace(&mut self.watches, on) != on {
            made::watch(on);
            (self.before, self.compiled) = (made::so_far(), compiled());
        }
        on
    }

    /// Takes in what happened in the frame that is about to end. Returns it in words.
    pub(crate) fn note(&mut self, mut happened: Happened) -> String {
        let now = made::so_far();
        happened.made = now.since(std::mem::replace(&mut self.before, now));
        let now = compiled();
        happened.pipelines = now.wrapping_sub(std::mem::replace(&mut self.compiled, now));
        if self.path.is_some() {
            self.rows.0.lock().unwrap_or_else(PoisonError::into_inner).0 = happened;
        }
        words(&happened)
    }

    /// The renderer reports a previous completed frame, once it has the GPU counters.
    #[cfg(feature = "nanite")]
    pub(crate) fn note_3d(&mut self, happened: &mut Happened, stats: &crate::render3d::Stats3D) {
        happened.pages_resident = stats.pages_resident;
        happened.pages_missing = stats.pages_missing;
        happened.shadows_waiting = stats.shadows_waiting;
        happened.triangles = stats.triangles;
        happened.overflow = stats.overflow;
        happened.shadow_overflow = stats.shadow_overflow;
        happened.clusters = stats.clusters_hardware + stats.clusters_software;
        happened.brick_triangles = stats.triangles_of_cubes;
        happened.shadow_pages_drawn = stats.shadow_pages_drawn;
        happened.shadow_geometry_missing = stats.shadow_geometry_missing;
        happened.forest_cut = stats.forest_cut;
        happened.vegetation = stats.vegetation_clusters;
        let water = stats.water;
        happened.water = [water.visible, water.omitted, water.wave_layers, water.unsimulated, water.ring_limit];
        happened.probe_faces = stats.light_probe_faces;
        happened.card_ms = stats.gpu_ms.iter().map(|(_, ms)| ms).sum();
        self.note_passes(&stats.gpu_ms, &stats.gpu_parts);
        self.note_light(&stats.light_counts);
        if let Some(left_out) = &stats.left_out {
            self.note_culling(left_out, stats.culling_ms());
        }
    }

    /// Takes in the GPU time of each pass, for a table of its own.
    #[cfg_attr(not(feature = "nanite"), allow(dead_code))]
    pub(crate) fn note_passes(&mut self, passes: &[(&'static str, f32)], parts: &[(&'static str, f32)]) {
        if self.path.is_some() && !passes.is_empty() {
            let frame = self.rows.0.lock().unwrap_or_else(PoisonError::into_inner).1.len();
            self.passes.push((frame, passes.to_vec()));
            // These times are already included in the passes. Keep their sum out of the frame total.
            if let Some(rows) = &mut self.parts {
                rows.push((frame, parts.to_vec()));
            }
        }
    }

    /// What culling left out two or three frames ago, and what it took of the GPU, 0 when nobody measures that.
    #[cfg(feature = "nanite")]
    pub(crate) fn note_culling(&mut self, left_out: &Culled3D, gpu_ms: f32) {
        if self.path.is_some() {
            let frame = self.rows.0.lock().unwrap_or_else(PoisonError::into_inner).1.len();
            self.culling.push((frame, *left_out, gpu_ms));
        }
    }

    /// Keeps the last numbers of `light_counts`, which are there only while that switch is on.
    #[cfg(feature = "nanite")]
    pub(crate) fn note_light(&mut self, counts: &[LightCount]) {
        if self.path.is_some() && !counts.is_empty() {
            self.light_counts.clear();
            self.light_counts.extend_from_slice(counts);
        }
    }

    /// Writes the table. Called when the window goes, because a program may end without coming back from its loop.
    pub(crate) fn write(&mut self) {
        let Some(path) = self.path.take() else { return };
        let rows = std::mem::take(&mut self.rows.0.lock().unwrap_or_else(PoisonError::into_inner).1);
        match std::fs::write(&path, table(&rows)) {
            Ok(()) => crate::core::log_info!("{} frames written to {}", rows.len(), path.display()),
            Err(why) => crate::core::log_warning!("Can't write frame log to {}: {why}", path.display()),
        }
        #[cfg(feature = "nanite")]
        if !self.culling.is_empty() {
            let path = path.with_extension("culling.csv");
            match std::fs::write(&path, table_of_culling(&std::mem::take(&mut self.culling))) {
                Ok(()) => crate::core::log_info!("Culling statistics written to {}", path.display()),
                Err(why) => crate::core::log_warning!("Can't write culling statistics to {}: {why}", path.display()),
            }
        }
        #[cfg(feature = "nanite")]
        for LightCount { name, mean, nearly_all, most } in self.light_counts.drain(..) {
            crate::core::log_info!("Light of a pixel, {name}: {mean:.2} in the mean, 95 % up to {nearly_all}, {most} at most");
        }
        let passes = std::mem::take(&mut self.passes);
        if passes.is_empty() {
            return;
        }
        if let Some(parts) = self.parts.take().filter(|rows| rows.iter().any(|(_, parts)| !parts.is_empty())) {
            let file = path.with_extension("parts.csv");
            match std::fs::write(&file, table_of_passes(&parts)) {
                Ok(()) => crate::core::log_info!("GPU times within passes written to {}", file.display()),
                Err(why) => crate::core::log_warning!("Can't write GPU times within passes to {}: {why}", file.display()),
            }
        }
        let path = path.with_extension("passes.csv");
        match std::fs::write(&path, table_of_passes(&passes)) {
            Ok(()) => crate::core::log_info!("GPU pass timings written to {}", path.display()),
            Err(why) => crate::core::log_warning!("Can't write GPU pass timings to {}: {why}", path.display()),
        }
    }
}

fn words(happened: &Happened) -> String {
    let mut text = String::new();
    let Happened { step, later, ticks, made, pipelines, pages_missing, probe_faces, card_ms, .. } = happened;
    let _ = write!(text, "Game time advanced by {:.1} ms in {ticks} ticks", step * 1e3);
    if *later != 0.0 {
        let _ = write!(text, ", rendering by {:+.1} ms more", later * 1e3);
    }
    text.push('.');
    if made.buffers + made.textures + made.heaps > 0 {
        let _ = write!(
            text,
            " Created {} buffers ({:.1} MiB), {} textures and {} heaps in {:.1} ms.",
            made.buffers,
            made.buffer_bytes as f64 / f64::from(1 << 20),
            made.textures,
            made.heaps,
            made.nanos as f64 / 1e6
        );
    }
    if *pipelines > 0 {
        let _ = write!(text, " Compiled {pipelines} pipelines.");
    }
    if *pages_missing > 0 {
        let _ = write!(text, " Missing mesh pages: {pages_missing}.");
    }
    if *probe_faces > 0 {
        let _ = write!(text, " Rendered light probe faces: {probe_faces}.");
    }
    if *card_ms > 0.0 {
        let _ = write!(text, " GPU time of a recent frame: {card_ms:.1} ms.");
    }
    text
}

fn table(rows: &[(FrameReport, Happened)]) -> String {
    let mut text = String::from("frame,since_last_ms,interval_ms,total_ms,cpu_ms,wait_ms");
    for stage in FrameStage::ALL {
        let _ = write!(text, ",{}_ms", stage.name());
    }
    text.push_str(",services_us,scene_us,world_us,collisions_us,provide_cells_us,scene_fixed_us,world_fixed_us,capture_transforms_us,after_fixed_us");
    text.push_str(",step_ms,later_ms,ticks,buffers,buffer_kib,textures,heaps,making_ms,pipelines");
    text.push_str(",pages_resident,pages_missing,shadows_waiting,triangles,probe_faces,card_ms,overflow,shadow_overflow,clusters,brick_triangles,water_surfaces,water_omitted,wave_tables,water_still,water_grid_limit,near_clusters,group_clusters,canopy_clusters,shadow_pages_drawn,shadow_geometry_missing,forest_cut\n");
    for (report, happened) in rows {
        let FrameReport { frame, since_last_ms, interval_ms, total_ms, cpu_ms, wait_ms, .. } = report;
        let _ = write!(text, "{frame},{since_last_ms:.3},{interval_ms:.3},{total_ms:.3},{cpu_ms:.3},{wait_ms:.3}");
        for stage in FrameStage::ALL {
            let _ = write!(text, ",{:.3}", report.stage(stage));
        }
        for micros in happened.update_us { let _ = write!(text, ",{micros}"); }
        let Happened { step, later, ticks, update_us: _, made, pipelines, pages_resident, pages_missing, shadows_waiting, triangles, probe_faces, card_ms, overflow, shadow_overflow, clusters, brick_triangles, vegetation, water, shadow_pages_drawn, shadow_geometry_missing, forest_cut } = happened;
        let [near, groups, canopy] = vegetation;
        let [surfaces, omitted, waves, still, grid_limit] = water;
        let shadows_waiting = u8::from(*shadows_waiting);
        let _ = write!(text, ",{:.3},{:.3},{ticks},{},{}", step * 1e3, later * 1e3, made.buffers, made.buffer_bytes >> 10);
        let _ = write!(text, ",{},{},{:.3},{pipelines}", made.textures, made.heaps, made.nanos as f64 / 1e6);
        let _ = writeln!(text, ",{pages_resident},{pages_missing},{shadows_waiting},{triangles},{probe_faces},{card_ms:.3},{overflow},{shadow_overflow},{clusters},{brick_triangles},{surfaces},{omitted},{waves},{still},{grid_limit},{near},{groups},{canopy},{shadow_pages_drawn},{shadow_geometry_missing},{forest_cut}");
    }
    text
}

/// A line for each frame and a column for each pass that any of them had.
fn table_of_passes(frames: &[(usize, Vec<(&'static str, f32)>)]) -> String {
    let mut names: Vec<&str> = vec![];
    for (name, _) in frames.iter().flat_map(|(_, passes)| passes) {
        if !names.contains(name) {
            names.push(name);
        }
    }
    let mut text = String::from("frame");
    for name in &names {
        let _ = write!(text, ",{}", name.replace(',', " "));
    }
    text.push('\n');
    for (frame, passes) in frames {
        let _ = write!(text, "{frame}");
        for name in &names {
            // `sum` of nothing is -0.0.
            let taken = passes.iter().filter(|(of, _)| of == name).fold(0.0f32, |all, (_, ms)| all + ms);
            let _ = write!(text, ",{taken:.3}");
        }
        text.push('\n');
    }
    text
}

/// A line for each frame in which it was counted.
#[cfg(feature = "nanite")]
fn table_of_culling(frames: &[(usize, Culled3D, f32)]) -> String {
    let mut text = String::from("frame");
    for of in ["objects", "clusters"] {
        for what in ["tested", "drawn", "outside", "occluded", "backfacing", "too_small"] {
            let _ = write!(text, ",{of}_{what}");
        }
    }
    text.push_str(",shadow_objects_drawn,shadow_clusters_tested,shadow_clusters_drawn,gpu_ms\n");
    for (frame, left_out, gpu_ms) in frames {
        let _ = write!(text, "{frame}");
        for counts in [&left_out.objects, &left_out.clusters] {
            let CullingCounts { drawn, outside, occluded, backfacing, too_small } = counts;
            let _ = write!(text, ",{},{drawn},{outside},{occluded},{backfacing},{too_small}", counts.tested());
        }
        let ShadowCulling { objects_drawn, clusters_tested, clusters_drawn } = left_out.shadows;
        let _ = writeln!(text, ",{objects_drawn},{clusters_tested},{clusters_drawn},{gpu_ms:.3}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "nanite")]
    #[test]
    fn culling_has_a_table_with_every_reason() {
        let counts = |of: u32| CullingCounts { drawn: of, outside: 2, occluded: 3, backfacing: 4, too_small: 5 };
        let shadows = ShadowCulling { objects_drawn: 6, clusters_tested: 9, clusters_drawn: 8 };
        let text = table_of_culling(&[(7, Culled3D { objects: counts(1), clusters: counts(10), shadows }, 0.25)]);
        let (names, line) = text.trim_end().split_once('\n').unwrap();
        assert_eq!(line, "7,15,1,2,3,4,5,24,10,2,3,4,5,6,9,8,0.250");
        assert_eq!(names.split(',').count(), line.split(',').count());
    }

    #[test]
    fn times_within_a_pass_share_its_frame_and_stay_out_of_its_total() {
        let path = Some(PathBuf::from("frames.csv"));
        assert!(FrameLog::new(None, true).parts.is_none());
        assert!(FrameLog::new(path.clone(), false).parts.is_none());
        let mut log = FrameLog::new(path, true);
        log.note_passes(&[("lighting", 2.0)], &[("lighting: shadow bits", 0.75), ("lighting: drawing", 1.25)]);
        assert_eq!(table_of_passes(&log.passes), "frame,lighting\n0,2.000\n");
        assert_eq!(table_of_passes(&log.parts.unwrap()), "frame,lighting: shadow bits,lighting: drawing\n0,0.750,1.250\n");
    }

    #[test]
    fn a_pass_that_only_some_frames_have_keeps_its_column() {
        let text = table_of_passes(&[(4, vec![("sky", 0.5)]), (5, vec![("grass", 1.0), ("sky", 0.25), ("grass", 0.5)])]);
        assert_eq!(text, "frame,sky,grass\n4,0.500,0.000\n5,0.250,1.500\n");
    }

    #[test]
    fn each_line_has_as_many_numbers_as_the_first_has_names() {
        let text = table(&[(FrameReport::default(), Happened { later: -0.001, overflow: 2, shadow_overflow: 8, shadow_pages_drawn: 17, shadow_geometry_missing: 4, forest_cut: 3, ..Default::default() })]);
        assert!(text.lines().next().unwrap().ends_with(",shadow_pages_drawn,shadow_geometry_missing,forest_cut"));
        assert!(text.lines().nth(1).unwrap().ends_with(",17,4,3"));
        let header = text.lines().next().unwrap();
        let values = text.lines().nth(1).unwrap();
        let i = header.split(',').position(|name| name == "overflow").unwrap();
        assert_eq!(header.split(',').nth(i + 1), Some("shadow_overflow"));
        assert_eq!(values.split(',').nth(i), Some("2"));
        assert_eq!(values.split(',').nth(i + 1), Some("8"));
        let counts: Vec<usize> = text.lines().map(|line| line.split(',').count()).collect();
        assert_eq!(counts.len(), 2);
        assert_eq!(counts[0], counts[1]);
    }

    #[test]
    fn a_script_after_the_fixed_step_is_separate_from_capturing_transforms() {
        let row = Happened { update_us: [1, 2, 3, 4, 5, 6, 7, 11, 24000], ticks: 1, ..Default::default() };
        let text = table(&[(FrameReport::default(), row)]);
        let (names, values) = text.trim_end().split_once('\n').unwrap();
        let columns = names.split(',').zip(values.split(',')).collect::<std::collections::HashMap<_, _>>();
        assert_eq!(columns["capture_transforms_us"], "11");
        assert_eq!(columns["after_fixed_us"], "24000");
        assert_eq!(columns["ticks"], "1");
    }

    #[test]
    fn a_frame_says_what_was_special() {
        let made = Made { buffers: 40, buffer_bytes: 3 << 20, heaps: 2, nanos: 1_500_000, ..Default::default() };
        let text = words(&Happened { step: 0.0061, ticks: 1, made, pipelines: 3, ..Default::default() });
        assert_eq!(
            text,
            "Game time advanced by 6.1 ms in 1 ticks. Created 40 buffers (3.0 MiB), 0 textures and 2 heaps in 1.5 ms. \
             Compiled 3 pipelines."
        );
    }
}
