//! How many faces of light probes fit into a frame while the light of a scene is found, by the time that they take.
//!
//! A fixed number of them is too much for one computer and too little for another. Here the processor's time and the GPU's are
//! measured, each by itself since they work beside each other, and the slower of the two decides. Without a display that holds the
//! program back the faces may add [`FrameTime::more_ms`] to a frame, and the one of both that would wait for the other may fill that time
//! too. With one they take what is left until the next refresh, where they cost nothing that anybody sees, and no more than that, because a
//! frame that misses a refresh is shown for twice as long.
//!
//! That goes for the first round, in which every probe gets some light. In the rounds after it a frame has at most four times the usual
//! number of faces, see `faces_now` in work.rs, so a fast computer has time left over then.
//!
//! With working GPU timers the usual count is a floor. An interactive device without timers can fall below that floor
//! when actual presentations are late. Offline captures keep their fixed budgets.

use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::parts::mark;
use crate::renderer::Late;
use crate::resources::Gpu;

/// What the host of a window knows about the time of its frames, for work that can be spread over them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameTime {
    /// Milliseconds that such work may add to a frame. With 0 it goes by fixed numbers, as in a tool that counts frames.
    pub more_ms: f32,
    /// Milliseconds between two images of the display that the program waits for, and 0 if it waits for none.
    pub refresh_ms: f32,
    /// Milliseconds that the processor worked for the last frame, without what it waited.
    pub busy_ms: f32,
}

/// How much of the time between two images a frame may fill. The rest is for what isn't measured, such as the canvas on top.
const FILLED: f32 = 0.85;
/// How many times as much the faces may add to a frame in the first seconds of a scene.
const EARLY: f32 = 1.6;
/// Milliseconds a face as long as nobody has measured any.
const FIRST: f32 = 2.0;

/// The last few times of something.
#[derive(Default)]
struct Lately {
    times: [f32; 8],
    known: usize,
}

impl Lately {
    fn note(&mut self, ms: f32) {
        if ms.is_finite() {
            self.times[self.known % self.times.len()] = ms.max(0.0);
            // Goes on in the upper half, so it never says again that only some are known.
            self.known = if self.known + 1 == self.times.len() * 2 { self.times.len() } else { self.known + 1 };
        }
    }

    /// The longest but one. A single slow frame has other reasons, and two of them say that it takes longer now.
    fn usual(&self) -> Option<f32> {
        let known = &self.times[..self.known.min(self.times.len())];
        let longest = |most: [f32; 2], ms: &f32| if *ms > most[0] { [*ms, most[0]] } else { [most[0], most[1].max(*ms)] };
        match known {
            [] => None,
            [only] => Some(*only),
            _ => Some(known.iter().fold([0.0; 2], longest)[1]),
        }
    }
}

/// Four marks in a frame, around its faces and around everything that comes after them.
struct Marks {
    queries: horizon_gpu::QuerySet,
    times: horizon_gpu::Buffer,
    /// With the number of faces.
    copies: Vec<(Late, u32)>,
    recording: Option<usize>,
}

impl Marks {
    const COUNT: u32 = 4;
    const BYTES: u64 = Self::COUNT as u64 * 8;

    fn new(gpu: &Gpu) -> Self {
        let queries = gpu.device.create_query_set(&horizon_gpu::QuerySetDescriptor {
            label: Some("pace of the probes"),
            ty: horizon_gpu::QueryType::Timestamp,
            count: Self::COUNT,
        });
        let times = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("pace of the probes"),
            size: Self::BYTES.next_multiple_of(horizon_gpu::QUERY_RESOLVE_BUFFER_ALIGNMENT),
            usage: horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self { queries, times, copies: vec![], recording: None }
    }
}

/// Some native drivers have no counter samples. Watch intervals in which
/// we actually submitted probe faces. Two misses cut the work in half.
/// A sustained recovery adds only one face, avoiding an immediate jump back
/// to the workload that made presentation stall.
#[derive(Default)]
struct DisplayPace {
    limit: Option<u32>,
    late: u32,
    timely: u32,
}

impl DisplayPace {
    fn observe(&mut self, elapsed_ms: f32, refresh_ms: f32, submitted: u32) {
        let target = if refresh_ms.is_finite() && refresh_ms > 0.0 { refresh_ms } else { 1000.0 / 60.0 };
        if submitted == 0 || !(0.1..300.0).contains(&elapsed_ms) {
            self.late = 0;
            self.timely = 0;
        } else if elapsed_ms > target * 1.2 {
            self.timely = 0;
            self.late += 1;
            if self.late >= 2 {
                self.limit = Some((submitted / 2).max(1).min(self.limit.unwrap_or(u32::MAX)));
                self.late = 0;
            }
        } else {
            self.late = 0;
            if elapsed_ms <= target * 1.05 && self.limit.is_some() {
                self.timely += 1;
                if self.timely >= 48 {
                    self.limit = self.limit.map(|limit| limit.saturating_add(1));
                    self.timely = 0;
                }
            } else {
                self.timely = 0;
            }
        }
    }
}

#[derive(Default)]
pub struct Pace {
    display: DisplayPace,
    time: FrameTime,
    /// Milliseconds a face, on the processor and on the GPU.
    faces: [Lately; 2],
    /// Milliseconds of everything else in a frame.
    others: [Lately; 2],
    began: Option<Instant>,
    /// Of the processor for the probes of the last frame.
    spent: f32,
    marks: Option<Marks>,
}

impl Pace {
    /// Comes ahead of each frame of a program that has a window.
    pub fn expect(&mut self, time: FrameTime) {
        self.time = time;
        if time.busy_ms > 0.0 {
            self.others[0].note(time.busy_ms - self.spent);
        }
        self.spent = 0.0;
    }

    fn is_on(&self) -> bool {
        self.time.more_ms > 0.0
    }

    pub(super) fn presented(&mut self, elapsed_ms: f32, submitted: u32) {
        if self.is_on() && !self.has_times() {
            self.display.observe(elapsed_ms, self.time.refresh_ms, submitted);
        } else {
            self.display = DisplayPace::default();
        }
    }

    fn has_times(&self) -> bool {
        self.faces[1].usual().is_some_and(|ms| ms > 0.0)
    }

    /// The faces that fit into this frame, or `None` where they go by numbers. As long as the GPU says nothing about its
    /// time there are no more than that. In the first seconds of a scene, `early`, they may take [`EARLY`] times as long.
    pub fn fits(&self, usual: u32, early: bool) -> Option<u32> {
        if !self.is_on() || usual == 0 {
            return None;
        }
        let busy = self.others.each_ref().map(|lately| lately.usual().unwrap_or(0.0));
        let all = self.whole(busy[0].max(busy[1]), if early { EARLY } else { 1.0 });
        let fits = |at: usize| ((all - busy[at]) / self.faces[at].usual().unwrap_or(FIRST).max(0.01)) as u32;
        // Some devices have such marks and answer nothing but zeros.
        if !self.has_times() {
            return Some(usual.min(self.display.limit.unwrap_or(usual)));
        }
        Some(fits(0).min(fits(1)).max(usual))
    }

    /// Milliseconds a face, on the processor and on the GPU.
    #[cfg(test)]
    pub fn costs(&self) -> [Option<f32>; 2] {
        self.faces.each_ref().map(Lately::usual)
    }

    /// Milliseconds that a frame takes with so many faces, and those that it may take.
    #[cfg(test)]
    pub fn takes(&self, faces: u32, early: bool) -> [f32; 2] {
        let [busy, face] = [&self.others, &self.faces].map(|both| both.each_ref().map(|lately| lately.usual().unwrap_or(0.0)));
        let whole = [0, 1].map(|at| busy[at] + face[at] * faces as f32);
        [whole[0].max(whole[1]), self.whole(busy[0].max(busy[1]), if early { EARLY } else { 1.0 })]
    }

    /// Milliseconds that a frame may fill whose other work takes so many, until the refresh that it reaches anyway. Without a display that
    /// holds the program back, and with one so fast that waiting for its next refresh takes no longer, it is what the faces may add.
    fn whole(&self, busy: f32, longer: f32) -> f32 {
        let FrameTime { more_ms, refresh_ms, .. } = self.time;
        let filled = refresh_ms * FILLED;
        if refresh_ms > more_ms { (busy / filled).ceil().max(1.0) * filled } else { busy + more_ms * longer }
    }

    /// The probes have their turn. Gives back what the marks around their faces go into.
    pub fn begin(&mut self, gpu: &Gpu) -> Option<horizon_gpu::QuerySet> {
        if !self.is_on() {
            self.marks = None;
            return None;
        }
        self.began = Some(Instant::now());
        if !gpu.caps.timestamps {
            return None;
        }
        let marks = self.marks.get_or_insert_with(|| Marks::new(gpu));
        let ms = gpu.queue.get_timestamp_period() / 1e6;
        for (late, faces) in &marks.copies {
            late.map();
            late.take(|bytes| {
                let ticks: &[u64] = bytemuck::cast_slice(bytes);
                let between = |from: usize| ticks[from + 1].saturating_sub(ticks[from]) as f32 * ms;
                self.faces[1].note(between(0) / *faces as f32);
                self.others[1].note(between(2));
            });
        }
        marks.recording = marks.copies.iter().position(|(late, _)| late.state() == Late::FREE);
        if marks.recording.is_none() && marks.copies.len() < 4 {
            marks.copies.push((Late::new(gpu, "pace of the probes read-back", Marks::BYTES), 0));
            marks.recording = Some(marks.copies.len() - 1);
        }
        marks.recording.map(|_| marks.queries.clone())
    }

    /// So many faces are handed over.
    pub fn end(&mut self, faces: u32) {
        self.spent = self.began.take().map_or(0.0, |began| began.elapsed().as_secs_f32() * 1e3);
        if faces > 0 && self.is_on() {
            self.faces[0].note(self.spent / faces as f32);
        }
        if let Some(marks) = &mut self.marks {
            marks.recording = marks.recording.filter(|_| faces > 0);
            if let Some(at) = marks.recording {
                marks.copies[at].1 = faces;
            }
        }
    }

    /// Everything but the faces is recorded into `encoder` from here on.
    pub fn frame_begins(&self, encoder: &mut horizon_gpu::CommandEncoder) {
        if let Some(marks) = self.marks.as_ref().filter(|marks| marks.recording.is_some()) {
            mark(encoder, &marks.queries, 2);
        }
    }

    pub fn frame_ends(&mut self, encoder: &mut horizon_gpu::CommandEncoder) {
        let Some(marks) = &mut self.marks else { return };
        let Some(at) = marks.recording.take() else { return };
        mark(encoder, &marks.queries, 3);
        encoder.resolve_query_set(&marks.queries, 0..Marks::COUNT, &marks.times, 0);
        let (late, _) = &marks.copies[at];
        encoder.copy_buffer_to_buffer(&marks.times, 0, &late.buffer, 0, Marks::BYTES);
        late.state.store(Late::RECORDED, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The faces in a frame that goes by numbers, and the fewest in one that goes by the time.
    const USUAL: u32 = 6;

    /// A computer that takes so many milliseconds for a face and for everything else, on the processor and on the GPU.
    struct Computer {
        face: [f32; 2],
        other: [f32; 2],
    }

    impl Computer {
        /// Draws frames as the renderer does, and returns the faces of the last one and what it took longer than without them.
        fn draw(&self, pace: &mut Pace, frames: u32, refresh_ms: f32) -> (u32, f32) {
            let mut last = (0, 0.0);
            for _ in 0..frames {
                pace.expect(FrameTime { more_ms: 3.5, refresh_ms, busy_ms: self.other[0] + pace.spent });
                let faces = pace.fits(USUAL, false).unwrap();
                let took = self.face.map(|ms| ms * faces as f32);
                pace.spent = took[0];
                for at in 0..2 {
                    pace.faces[at].note(took[at] / faces as f32);
                }
                pace.others[1].note(self.other[1]);
                let whole = |faces: [f32; 2]| (self.other[0] + faces[0]).max(self.other[1] + faces[1]);
                last = (faces, whole(took) - whole([0.0; 2]));
            }
            last
        }
    }

    #[test]
    fn faces_take_no_longer_than_they_may() {
        for (face, other, expected) in [
            // The processor waits 2.4 ms for the GPU, and has them for the faces as well.
            ([0.65, 0.45], [2.0, 4.4], 7),
            ([0.2, 0.05], [2.0, 4.4], 29),
            // Four and three of these would fit, and one of the last not even by itself. The usual ones are drawn all the same.
            ([1.2, 0.45], [2.0, 4.4], USUAL),
            ([0.3, 1.0], [2.0, 9.0], USUAL),
            ([9.0, 3.0], [8.0, 20.0], USUAL),
        ] {
            let mut pace = Pace::default();
            let (faces, longer) = Computer { face, other }.draw(&mut pace, 20, 0.0);
            assert_eq!(faces, expected, "{face:?}");
            assert!(longer <= 3.5 || faces == USUAL, "{face:?} {longer}");
        }
    }

    #[test]
    fn with_a_display_they_fill_the_time_until_its_next_image() {
        let fast = Computer { face: [0.65, 0.45], other: [2.0, 4.4] };
        // Between two images of 60 a second there is room for more. With 144 a second there is room for three, and the usual ones are drawn.
        for (hz, expected) in [(60.0, 18), (144.0, USUAL)] {
            let mut pace = Pace::default();
            let refresh_ms = 1e3 / hz;
            let (faces, _) = fast.draw(&mut pace, 20, refresh_ms);
            assert_eq!(faces, expected, "{hz}");
            assert!(faces == USUAL || faces as f32 * 0.65 + 2.0 <= refresh_ms && faces as f32 * 0.45 + 4.4 <= refresh_ms);
        }
        // A frame that takes longer than one image waits for the second one anyway.
        let slow = Computer { face: [0.65, 0.45], other: [5.0, 20.0] };
        let (faces, _) = slow.draw(&mut Pace::default(), 20, 1e3 / 60.0);
        assert_eq!(faces, 18);
    }

    /// The faces of each frame of a first round, and what the frame took with them, on a computer whose processor needs so many
    /// milliseconds for a face, frame by frame. The GPU takes a third less.
    fn first_round(face: &[f32], refresh_ms: f32) -> Vec<(u32, f32)> {
        const OTHER: [f32; 2] = [2.0, 1.0];
        let mut pace = Pace::default();
        let frame = |&face: &f32| {
            pace.expect(FrameTime { more_ms: 3.5, refresh_ms, busy_ms: OTHER[0] + pace.spent });
            // As in `faces_now`, which has four times the usual number where nobody goes by the time.
            let faces = pace.fits(USUAL, true).unwrap_or(USUAL * 4);
            pace.spent = face * faces as f32;
            pace.faces[0].note(face);
            pace.faces[1].note(face / 1.5);
            pace.others[1].note(OTHER[1]);
            (faces, OTHER[0] + pace.spent)
        };
        face.iter().map(frame).collect()
    }

    /// Milliseconds for a face, frame by frame. What it took on Vulkan and on DX12 when nothing else ran, more than that, and last a
    /// computer on which something else begins and ends.
    fn computers() -> Vec<Vec<f32>> {
        let jumps = [0.3, 8.5, 0.3, 1.2, 0.6, 8.5, 2.4, 0.3].map(|face| [face; 30]).concat();
        let mut all = [0.16, 0.3, 0.6, 1.2].map(|face| vec![face; 100]).to_vec();
        all.push(jumps);
        all
    }

    #[test]
    fn a_display_of_60_hz_brings_half_as_many_faces_again() {
        for face in computers() {
            let [without, with] = [0.0, 1e3 / 60.0].map(|refresh_ms| first_round(&face, refresh_ms).iter().map(|(faces, _)| faces).sum::<u32>());
            assert!(with * 2 > without * 3, "{with} faces with a display of 60 images a second, {without} without, {} ms for the first", face[0]);
        }
    }

    #[test]
    fn no_frame_of_a_first_round_goes_over_its_time() {
        for (refresh_ms, may) in [(0.0, 2.0 + 3.5 * EARLY), (1e3 / 60.0, 1e3 / 60.0 * FILLED)] {
            for face in computers() {
                for (frame, (faces, took)) in first_round(&face, refresh_ms).into_iter().enumerate() {
                    // That a face takes longer now is known once two of them did. And the usual number is always drawn, however long it
                    // takes, so only a frame with more faces than that has to keep to its time.
                    let is_new = frame < 2 || face[frame] > face[frame - 1].min(face[frame - 2]);
                    let is_in_time = faces == USUAL || took <= may + 1e-3;
                    assert!(is_new || is_in_time, "frame {frame}: {faces} faces of {} ms took {took} of {may} ms", face[frame]);
                }
            }
        }
    }

    /// Beside builds and other programs on the GPU a face took about 1.5 ms, and by the time alone there were one or two in a frame.
    #[test]
    fn a_busy_computer_draws_no_fewer_faces_than_by_numbers() {
        for face in [1.5, 4.0, 8.5] {
            for refresh_ms in [0.0, 1e3 / 60.0, 1e3 / 144.0] {
                let faces: Vec<_> = first_round(&[face; 60], refresh_ms).into_iter().map(|(faces, _)| faces).collect();
                assert!(faces.iter().all(|faces| *faces >= USUAL), "{face} ms, {refresh_ms} ms: {faces:?}");
                // Only a display that leaves much time has room for more of the first ones.
                assert!(refresh_ms > 10.0 && face < 2.0 || faces.iter().all(|faces| *faces == USUAL), "{face} ms, {refresh_ms} ms: {faces:?}");
            }
            // And the same after the first seconds.
            let mut pace = Pace::default();
            let (faces, _) = Computer { face: [face; 2], other: [5.0, 10.0] }.draw(&mut pace, 20, 0.0);
            assert_eq!(faces, USUAL, "{face} ms");
        }
    }

    #[test]
    fn one_slow_frame_changes_nothing_and_two_do() {
        let mut lately = Lately::default();
        assert_eq!(lately.usual(), None);
        (0..20).for_each(|_| lately.note(0.5));
        lately.note(9.0);
        assert_eq!(lately.usual(), Some(0.5));
        lately.note(3.0);
        assert_eq!(lately.usual(), Some(3.0));
        (0..8).for_each(|_| lately.note(0.4));
        assert_eq!(lately.usual(), Some(0.4));
        lately.note(f32::NAN);
        assert_eq!(lately.usual(), Some(0.4));
    }

    #[test]
    fn unmeasured_interactive_frames_back_off_without_starving_the_probe_queue() {
        let mut pace = Pace::default();
        let live = FrameTime { more_ms: 3.5, ..Default::default() };
        pace.expect(live);
        let step = |p: &mut Pace, ms, faces| {
            p.presented(ms, faces);
            p.fits(6, false).unwrap()
        };
        assert_eq!(step(&mut pace, 126., 24), 6);
        assert_eq!(step(&mut pace, 35., 6), 3);
        assert_eq!(step(&mut pace, 24., 3), 3);
        assert_eq!(step(&mut pace, 24., 3), 1);
        for _ in 0..4 { assert_eq!(step(&mut pace, 51., 1), 1); }
        for _ in 0..47 { assert_eq!(step(&mut pace, 14., 1), 1); }
        assert_eq!(step(&mut pace, 14., 1), 2);
        pace.expect(FrameTime::default());
        assert_eq!(pace.fits(6, false), None);
        pace.expect(live);
        pace.faces[1].note(0.35);
        assert!(step(&mut pace, 30., 2) >= 6);
    }

    #[test]
    fn missing_probe_marks_do_not_make_loading_or_idle_frames_limit_interactive_work() {
        let mut pace = Pace::default();
        pace.expect(FrameTime { more_ms: 3.5, refresh_ms: 1000.0 / 30., ..Default::default() });
        for (ms, faces) in [(35.,6), (35.,6), (90.,6), (120.,0), (90.,6), (800.,6), (60.,6), (15.,6)] {
            pace.presented(ms,faces);
            assert_eq!(pace.fits(6, false), Some(6));
        }
    }

    #[test]
    fn nobody_who_counts_frames_is_held_back() {
        let mut pace = Pace::default();
        assert_eq!(pace.fits(6, false), None);
        pace.expect(FrameTime { more_ms: 3.5, ..Default::default() });
        // Nothing is measured yet, and the scene is still loading at 0.
        assert_eq!((pace.fits(6, false), pace.fits(0, false)), (Some(6), None));
        // The GPU gives no times.
        pace.faces[0].note(0.1);
        assert_eq!(pace.fits(6, false), Some(6));
        pace.faces[1].note(0.0);
        assert_eq!(pace.fits(6, false), Some(6));
    }
}
