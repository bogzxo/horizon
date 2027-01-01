//! What a step of a frame consists of, each piece with a time of its own.
//!
//! A step that does several things calls [`FrameContext::part`](crate::frame::FrameContext::part) behind each of them. The
//! times are in [`Stats3D::gpu_parts`](crate::Stats3D::gpu_parts) and cost nothing while nobody measures.

/// Writes the time at which all work before it is done. An empty compute pass can do that on every device that has timestamps.
pub fn mark(encoder: &mut horizon_gpu::CommandEncoder, queries: &horizon_gpu::QuerySet, at: u32) {
    encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor {
        label: None,
        timestamp_writes: Some(horizon_gpu::ComputePassTimestampWrites {
            query_set: queries,
            beginning_of_pass_write_index: Some(at),
            end_of_pass_write_index: None,
        }),
    });
}

/// The pieces of one view while it is recorded.
pub struct Parts {
    pub queries: horizon_gpu::QuerySet,
    /// Where the time of the first piece goes, and how many there may be.
    pub first: u32,
    pub most: usize,
    /// The step that is being recorded, by its place in `FRAME`.
    pub step: usize,
    /// The step and the name of each piece so far.
    pub found: Vec<(usize, &'static str)>,
}

impl Parts {
    pub fn end(&mut self, encoder: &mut horizon_gpu::CommandEncoder, name: &'static str) {
        if self.found.len() < self.most {
            mark(encoder, &self.queries, self.first + self.found.len() as u32);
            self.found.push((self.step, name));
        }
    }
}

/// Ticks of each piece. `steps` has the time at which each step begins and `ends` that at which each piece ends. A piece begins
/// where the one before it in the same step has ended.
pub fn ticks<'a>(found: &'a [(usize, &'static str)], steps: &'a [u64], ends: &'a [u64]) -> impl Iterator<Item = (&'static str, u64)> + 'a {
    let mut before = None;
    found.iter().zip(ends).map(move |((step, name), end)| {
        let begin = before.replace((*step, *end)).filter(|(last, _)| last == step).map_or(steps[*step], |(_, end)| end);
        (*name, end.saturating_sub(begin))
    })
}

/// Adds a time to the one of the same name.
pub fn add(times: &mut Vec<(&'static str, f32)>, name: &'static str, ms: f32) {
    match times.iter_mut().find(|(known, _)| *known == name) {
        Some((_, sum)) => *sum += ms,
        None => times.push((name, ms)),
    }
}

#[test]
fn a_piece_begins_where_the_one_before_it_ended() {
    let found = [(1, "bits"), (1, "drawing"), (2, "sky")];
    let times: Vec<_> = ticks(&found, &[0, 100, 200, 260], &[130, 195, 240]).collect();
    assert_eq!(times, [("bits", 30), ("drawing", 65), ("sky", 40)]);
    let mut sums = vec![];
    [("bits", 1.0), ("drawing", 2.0), ("bits", 0.5)].into_iter().for_each(|(name, ms)| add(&mut sums, name, ms));
    assert_eq!(sums, [("bits", 1.5), ("drawing", 2.0)]);
}
