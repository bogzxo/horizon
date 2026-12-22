//! The measuring side shared by the workloads: balanced order, warmups, raw samples, counts and a
//! parity hash. No thresholds anywhere: a workload reports what it measured and the ordinary tests
//! next to it hold the results of the candidates to each other.

use horizon_graphics::Canvas;
use std::fmt::Write as _;
use std::hint::black_box;
use std::time::Instant;

/// What a candidate reports for a frame: named counts. The counts of the last frame of a sample must
/// be the same in every sample, so a candidate whose frames differ cycles through exactly `inner` of
/// them and is back where it began after each sample.
pub type Counts = Vec<(&'static str, u64)>;

/// One way of producing a result, with the state it keeps from one frame to the next.
pub struct Candidate<'a> {
    pub name: &'static str,
    pub run: Box<dyn FnMut() -> Counts + 'a>,
}

impl<'a> Candidate<'a> {
    pub fn new(name: &'static str, run: impl FnMut() -> Counts + 'a) -> Self {
        Self {
            name,
            run: Box::new(run),
        }
    }
}

/// How a workload is timed. `inner` frames make one sample so a sample is far longer than the
/// clock's tick; every number printed is nanoseconds per frame (a sample divided by `inner`).
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub warmups: usize,
    pub rounds: usize,
    pub inner: usize,
}

fn env_usize(name: &str) -> Option<usize> {
    std::env::var(name)
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

impl Plan {
    /// `HORIZON_WORKLOAD_WARMUPS` (3), `HORIZON_WORKLOAD_ROUNDS` (16) and `HORIZON_WORKLOAD_INNER`
    /// (the workload's own default) change it.
    pub fn from_env(inner: usize) -> Self {
        Self {
            warmups: env_usize("HORIZON_WORKLOAD_WARMUPS").unwrap_or(3),
            rounds: env_usize("HORIZON_WORKLOAD_ROUNDS").unwrap_or(16),
            inner: env_usize("HORIZON_WORKLOAD_INNER").unwrap_or(inner),
        }
    }
}

/// Everything one candidate measured, in the order the samples were taken.
pub struct Series {
    pub name: &'static str,
    pub counts: Counts,
    /// Nanoseconds per frame, one entry per round.
    pub ns_per_frame: Vec<f64>,
    /// Where in the round's order the candidate ran, one entry per round.
    pub positions: Vec<usize>,
}

pub struct Report {
    pub workload: String,
    pub plan: Plan,
    pub requested_rounds: usize,
    pub series: Vec<Series>,
}

/// Nearest-rank percentile of a sorted slice, `p` in `0..=100`. With fewer than `100 / (100 - p)`
/// samples it is the maximum, which is all a tail can be said to be then.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

impl Series {
    pub fn sorted(&self) -> Vec<f64> {
        let mut v = self.ns_per_frame.clone();
        v.sort_by(f64::total_cmp);
        v
    }
    pub fn median(&self) -> f64 {
        let s = self.sorted();
        let n = s.len();
        if n % 2 == 1 {
            s[n / 2]
        } else {
            (s[n / 2 - 1] + s[n / 2]) / 2.0
        }
    }
}

/// The order of the candidates in round `r` of `n`: a rotation by `r`, run backwards on every
/// second pass of the rotation, so each candidate takes each place equally often and has each
/// other candidate before it and after it equally often over `2n` rounds.
fn order(round: usize, n: usize) -> Vec<usize> {
    let mut o: Vec<usize> = (0..n).map(|i| (i + round) % n).collect();
    if (round / n) % 2 == 1 {
        o.reverse();
    }
    o
}

/// Times the candidates against each other. Every candidate warms up first, then each round runs
/// each once in the balanced order. The rounds are rounded up to a multiple of `2n` so the balance
/// is exact; the request and what ran are both in the report. Panics when a candidate's counts
/// change between frames, which would mean it was not doing the same work each time.
pub fn run_balanced(workload: &str, plan: Plan, candidates: &mut [Candidate<'_>]) -> Report {
    assert!(
        !cfg!(debug_assertions) || std::env::var_os("HORIZON_WORKLOAD_ALLOW_DEBUG").is_some(),
        "timings from a debug build mean nothing: run with --release \
         (or set HORIZON_WORKLOAD_ALLOW_DEBUG=1 to see the output anyway)"
    );
    measure(workload, plan, candidates)
}

/// [`run_balanced`] without the build-profile guard, for the tests of the harness itself.
pub fn measure(workload: &str, plan: Plan, candidates: &mut [Candidate<'_>]) -> Report {
    let n = candidates.len();
    assert!(n >= 2, "a comparison needs two candidates");
    let period = 2 * n;
    let rounds = plan.rounds.div_ceil(period) * period;

    let mut series: Vec<Series> = candidates
        .iter()
        .map(|c| Series {
            name: c.name,
            counts: Vec::new(),
            ns_per_frame: Vec::with_capacity(rounds),
            positions: Vec::with_capacity(rounds),
        })
        .collect();

    // A warmup is a whole sample, so a candidate that cycles through `inner` frames is back at the
    // start of its cycle when the timing begins.
    for w in 0..plan.warmups {
        for i in order(w, n) {
            let mut counts = Vec::new();
            for _ in 0..plan.inner {
                counts = black_box((candidates[i].run)());
            }
            if series[i].counts.is_empty() {
                series[i].counts = counts;
            } else {
                assert_eq!(
                    series[i].counts, counts,
                    "{} changed its work",
                    series[i].name
                );
            }
        }
    }
    for round in 0..rounds {
        for (place, i) in order(round, n).into_iter().enumerate() {
            let start = Instant::now();
            let mut counts = Vec::new();
            for _ in 0..plan.inner {
                counts = black_box((candidates[i].run)());
            }
            let elapsed = start.elapsed();
            assert_eq!(
                series[i].counts, counts,
                "{} changed its work",
                series[i].name
            );
            series[i]
                .ns_per_frame
                .push(elapsed.as_nanos() as f64 / plan.inner as f64);
            series[i].positions.push(place);
        }
    }
    Report {
        workload: workload.to_owned(),
        plan,
        requested_rounds: plan.rounds,
        series,
    }
}

impl Report {
    /// The text a run prints: the plan, then per candidate its counts, every raw sample, and the
    /// minimum, median, 90th and 99th percentile and maximum, in nanoseconds per frame. The last
    /// column is the median over the first candidate's median in this run, nothing more.
    pub fn text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "workload {}: warmups {}, rounds {} (requested {}), frames per sample {}, ns per frame",
            self.workload,
            self.plan.warmups,
            self.series[0].ns_per_frame.len(),
            self.requested_rounds,
            self.plan.inner
        );
        let base = self.series[0].median();
        for s in &self.series {
            let sorted = s.sorted();
            let _ = writeln!(out, "  {}", s.name);
            let counts: Vec<String> = s.counts.iter().map(|(k, v)| format!("{k}={v}")).collect();
            let _ = writeln!(out, "    counts: {}", counts.join(" "));
            let raw: Vec<String> = s.ns_per_frame.iter().map(|v| format!("{v:.0}")).collect();
            let _ = writeln!(out, "    raw: [{}]", raw.join(", "));
            let _ = writeln!(
                out,
                "    min {:.0}  median {:.0}  p90 {:.0}  p99 {:.0}  max {:.0}  median/first {:.3}",
                sorted[0],
                s.median(),
                percentile(&sorted, 90.0),
                percentile(&sorted, 99.0),
                sorted[sorted.len() - 1],
                s.median() / base
            );
        }
        out
    }

    /// The same as JSON, for a file kept as evidence.
    pub fn json(&self) -> String {
        let mut out = String::new();
        let _ = write!(
            out,
            "{{\"workload\":\"{}\",\"warmups\":{},\"rounds\":{},\"inner\":{},\"unit\":\"ns_per_frame\",\"candidates\":[",
            self.workload,
            self.plan.warmups,
            self.series[0].ns_per_frame.len(),
            self.plan.inner
        );
        for (i, s) in self.series.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "{{\"name\":\"{}\",\"counts\":{{", s.name);
            for (j, (k, v)) in s.counts.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                let _ = write!(out, "\"{k}\":{v}");
            }
            let _ = write!(out, "}},\"samples\":[");
            for (j, v) in s.ns_per_frame.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{v:.0}");
            }
            let _ = write!(out, "],\"positions\":{:?}}}", s.positions);
        }
        out.push_str("]}");
        out
    }

    /// Prints the report, and writes the JSON under `HORIZON_WORKLOAD_OUT` when it is set (a
    /// directory; keep it on C:).
    pub fn emit(&self) {
        println!("{}", self.text());
        if let Some(dir) = std::env::var_os("HORIZON_WORKLOAD_OUT") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).expect("create HORIZON_WORKLOAD_OUT");
            std::fs::write(dir.join(format!("{}.json", self.workload)), self.json())
                .expect("write the workload json");
        }
    }
}

#[cfg(test)]
/// Takes out of a `Debug` text what is not part of what was drawn but of the images it was drawn
/// with: the pixels of an image, its update history and its revision. The glyph atlas is one image
/// shared by every thread, so its pixels change while tests run side by side, and a canvas that
/// points at it would hash differently from one built a moment before. What stays is each image's
/// size and filter, and every quad, vertex, batch and clip.
fn without_image_contents(text: &str) -> String {
    let mut out = String::with_capacity(text.len() / 4);
    let mut rest = text;
    'scan: while !rest.is_empty() {
        for key in ["rgba: [", "history: ["] {
            if let Some(tail) = rest.strip_prefix(key) {
                let mut depth = 1usize;
                let mut end = tail.len();
                for (i, c) in tail.char_indices() {
                    match c {
                        '[' => depth += 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                end = i + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                out.push_str(&key[..key.len() - 1]);
                out.push_str("[..]");
                rest = &tail[end..];
                continue 'scan;
            }
        }
        for key in ["revision: ", "floor: "] {
            if let Some(tail) = rest.strip_prefix(key) {
                let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
                out.push_str(key);
                rest = &tail[digits..];
                continue 'scan;
            }
        }
        let c = rest.chars().next().expect("not empty");
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Compare all commands and shared texture contents from one observation.
pub fn assert_same(a: &Canvas, b: &Canvas, context: impl std::fmt::Display) {
    let pair = Canvas::render_snapshots([a, b]);
    for (index, (left, right)) in pair[0].iter().zip(&pair[1]).enumerate() {
        assert_eq!(left, right, "{context} at record {index}");
    }
    assert_eq!(pair[0].len(), pair[1].len(), "{context} record count");
}

pub fn debug_hash(value: &Canvas) -> u64 {
    record_hash(Canvas::render_snapshots([value]).pop().unwrap())
}
pub fn record_hash(records: Vec<String>) -> u64 {
    let text = records.join("\n");
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for b in text.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// A small deterministic generator, so every run sees the same scene.
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    pub fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_track_pixels_clip_geometry_and_keys_across_frames() {
        use horizon_graphics::{Color, Filter, Image, Rect};
        let image = Image::from_rgba(1, 1, [0, 0, 0, 255], Filter::Nearest).unwrap();
        let paint = |width, x, key| {
            let mut c = Canvas::new();
            c.clipped(Rect::new(0., 0., width, 12.), |c| {
                c.with_quad_key(key, |c| {
                    c.image(&image, Rect::new(x, 0., 8., 8.), Color::WHITE)
                });
            });
            c
        };
        let original = paint(6., 0., 7);
        let before = debug_hash(&original);
        image.update(0, 0, 1, 1, &[255, 0, 0, 255]).unwrap();
        let after = debug_hash(&original);
        assert_ne!(before, after);
        assert_same(&original, &paint(6., 0., 7), "unchanged");
        assert_ne!(after, debug_hash(&paint(5., 0., 7)));
        assert_ne!(after, debug_hash(&paint(6., 1., 7)));
        assert_ne!(after, debug_hash(&paint(6., 0., 8)));
    }

    #[test]
    fn the_order_is_balanced_over_two_passes() {
        for n in 2..=5 {
            let mut place = vec![vec![0usize; n]; n];
            let mut before = vec![vec![0usize; n]; n];
            for round in 0..2 * n {
                let o = order(round, n);
                for (p, &c) in o.iter().enumerate() {
                    place[c][p] += 1;
                    for &earlier in &o[..p] {
                        before[c][earlier] += 1;
                    }
                }
            }
            for c in 0..n {
                assert!(place[c].iter().all(|&k| k == 2), "n {n}: {place:?}");
                for o in 0..n {
                    if o != c {
                        assert_eq!(before[c][o], n, "n {n} {c} after {o}: {before:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn image_contents_are_left_out_of_the_hash_and_everything_else_is_kept() {
        let a = "Batch { image: Some(Image(ImageData { width: 4, pixels: RwLock { data: Pixels { rgba: [1, 2, 3], revision: 7, history: [(1, [0, 0, 4, 4])], floor: 1 } } })), clip: None }";
        let b = a
            .replace("[1, 2, 3]", "[9, 9]")
            .replace("revision: 7", "revision: 12")
            .replace("[(1, [0, 0, 4, 4])]", "[]");
        assert_eq!(without_image_contents(a), without_image_contents(&b));
        assert!(without_image_contents(a).contains("width: 4"));
        assert_ne!(
            without_image_contents(a),
            without_image_contents(&a.replace("width: 4", "width: 5"))
        );
        assert_ne!(
            without_image_contents(a),
            without_image_contents(&a.replace("clip: None", "clip: Some(1)"))
        );
    }

    #[test]
    fn percentiles_are_nearest_rank() {
        let s: Vec<f64> = (1..=10).map(f64::from).collect();
        assert_eq!(percentile(&s, 50.0), 5.0);
        assert_eq!(percentile(&s, 90.0), 9.0);
        assert_eq!(percentile(&s, 99.0), 10.0);
        assert_eq!(percentile(&s, 100.0), 10.0);
    }

    #[test]
    fn a_run_reports_every_raw_sample_and_the_counts() {
        let mut cands = vec![
            Candidate::new("a", || vec![("n", 3)]),
            Candidate::new("b", || vec![("n", 3)]),
        ];
        let plan = Plan {
            warmups: 1,
            rounds: 3,
            inner: 2,
        };
        let report = measure("shape", plan, &mut cands);
        assert_eq!(report.series[0].ns_per_frame.len(), 4);
        assert_eq!(report.series[1].positions.len(), 4);
        assert!(report.text().contains("counts: n=3"));
        assert!(report.json().contains("\"samples\":["));
    }
}
