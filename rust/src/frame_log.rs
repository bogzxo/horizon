//! Every frame of a run as a line in a table, `HORIZON_FRAME_LOG=frames.csv`, and what was special about a slow one for the
//! log, `HORIZON_LOG_SLOW=12`. A run without either only asks whether they are on.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::core::diagnostics::{FrameHook, FrameReport, FrameStage};
use crate::graphics::made::{self, Made};
use crate::graphics::pipeline_store::compiled;

/// What the host knows of a frame besides its times.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Happened {
    /// Seconds that the game went on by.
    pub(crate) step: f64,
    /// Seconds that the picture shows the world later than that.
    pub(crate) later: f64,
    /// Steps of the physics.
    pub(crate) ticks: usize,
    pub(crate) made: Made,
    /// Compiled since the frame before, on any thread. One that the frame waits for can take seconds.
    pub(crate) pipelines: u32,
    pub(crate) pages_resident: u32,
    pub(crate) pages_missing: u32,
    /// Shadows may still get finer or appear.
    pub(crate) shadows_waiting: bool,
    pub(crate) triangles: u32,
    pub(crate) probe_faces: u32,
    /// The card's part of a frame two or three before this one, 0 when nobody measures it.
    pub(crate) card_ms: f32,
}

/// Rows that are made room for, so that the table seldom has to move while the game runs. Ten minutes at 165 a second.
const ROOM: usize = 100_000;

pub(crate) struct FrameLog {
    path: Option<PathBuf>,
    before: Made,
    compiled: u32,
    watches: bool,
    rows: Arc<Rows>,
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
    pub(crate) fn new(path: Option<PathBuf>) -> Self {
        Self { path, before: Made::default(), compiled: 0, watches: false, rows: Arc::default() }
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

    /// Writes the table. Called when the window goes, because a program may end without coming back from its loop.
    pub(crate) fn write(&mut self) {
        let Some(path) = self.path.take() else { return };
        let rows = std::mem::take(&mut self.rows.0.lock().unwrap_or_else(PoisonError::into_inner).1);
        match std::fs::write(&path, table(&rows)) {
            Ok(()) => crate::core::log_info!("{} frames are in {}.", rows.len(), path.display()),
            Err(why) => crate::core::log_warning!("The frames can't be written to {}: {why}.", path.display()),
        }
    }
}

fn words(happened: &Happened) -> String {
    let mut text = String::new();
    let Happened { step, later, ticks, made, pipelines, pages_missing, probe_faces, card_ms, .. } = happened;
    let _ = write!(text, "The game went on by {:.1} ms in {ticks} ticks", step * 1e3);
    if *later != 0.0 {
        let _ = write!(text, ", the picture by {:+.1} more", later * 1e3);
    }
    text.push('.');
    if made.buffers + made.textures + made.heaps > 0 {
        let _ = write!(
            text,
            " {} buffers with {:.1} MiB, {} textures and {} heaps were made in {:.1} ms.",
            made.buffers,
            made.buffer_bytes as f64 / f64::from(1 << 20),
            made.textures,
            made.heaps,
            made.nanos as f64 / 1e6
        );
    }
    if *pipelines > 0 {
        let _ = write!(text, " {pipelines} pipelines were compiled.");
    }
    if *pages_missing > 0 {
        let _ = write!(text, " {pages_missing} pages of meshes are missing.");
    }
    if *probe_faces > 0 {
        let _ = write!(text, " {probe_faces} faces of light probes were drawn.");
    }
    if *card_ms > 0.0 {
        let _ = write!(text, " The card took {card_ms:.1} ms for a frame shortly before.");
    }
    text
}

fn table(rows: &[(FrameReport, Happened)]) -> String {
    let mut text = String::from("frame,since_last_ms,interval_ms,total_ms,cpu_ms,wait_ms");
    for stage in FrameStage::ALL {
        let _ = write!(text, ",{}_ms", stage.name());
    }
    text.push_str(",step_ms,later_ms,ticks,buffers,buffer_kib,textures,heaps,making_ms,pipelines");
    text.push_str(",pages_resident,pages_missing,shadows_waiting,triangles,probe_faces,card_ms\n");
    for (report, happened) in rows {
        let FrameReport { frame, since_last_ms, interval_ms, total_ms, cpu_ms, wait_ms, .. } = report;
        let _ = write!(text, "{frame},{since_last_ms:.3},{interval_ms:.3},{total_ms:.3},{cpu_ms:.3},{wait_ms:.3}");
        for stage in FrameStage::ALL {
            let _ = write!(text, ",{:.3}", report.stage(stage));
        }
        let Happened { step, later, ticks, made, pipelines, pages_resident, pages_missing, shadows_waiting, triangles, probe_faces, card_ms } = happened;
        let shadows_waiting = u8::from(*shadows_waiting);
        let _ = write!(text, ",{:.3},{:.3},{ticks},{},{}", step * 1e3, later * 1e3, made.buffers, made.buffer_bytes >> 10);
        let _ = write!(text, ",{},{},{:.3},{pipelines}", made.textures, made.heaps, made.nanos as f64 / 1e6);
        let _ = writeln!(text, ",{pages_resident},{pages_missing},{shadows_waiting},{triangles},{probe_faces},{card_ms:.3}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_has_as_many_numbers_as_the_first_has_names() {
        let text = table(&[(FrameReport::default(), Happened { later: -0.001, ..Default::default() })]);
        let counts: Vec<usize> = text.lines().map(|line| line.split(',').count()).collect();
        assert_eq!(counts.len(), 2);
        assert_eq!(counts[0], counts[1]);
    }

    #[test]
    fn a_frame_says_what_was_special() {
        let made = Made { buffers: 40, buffer_bytes: 3 << 20, heaps: 2, nanos: 1_500_000, ..Default::default() };
        let text = words(&Happened { step: 0.0061, ticks: 1, made, pipelines: 3, ..Default::default() });
        assert_eq!(
            text,
            "The game went on by 6.1 ms in 1 ticks. 40 buffers with 3.0 MiB, 0 textures and 2 heaps were made in 1.5 ms. \
             3 pipelines were compiled."
        );
    }
}
