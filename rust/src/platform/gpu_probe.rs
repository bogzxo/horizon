//! Queue time between pass markers includes queue idle gaps and other submissions.
//! Capture and presentation follow the second marker. Never wait for a mapping.
use super::*;
use crate::core::diagnostics::GpuStats;
use std::sync::mpsc::{self, Receiver};

pub(super) struct Probe {
    timer: Option<Timer>,
    report_at: Option<Instant>,
    memory: Option<u64>,
    latest: Option<f64>,
    // Tag the outstanding mapping, never the cached diagnostic value.
    adaptive_sample: bool,
    /// A trial wants the time of every single frame and asks for it itself.
    of_trial: bool,
}
struct Timer {
    queries: horizon_gpu::QuerySet,
    resolve: horizon_gpu::Buffer,
    staging: horizon_gpu::Buffer,
    pending: Option<Receiver<bool>>,
}
fn milliseconds(bytes: &[u8], period: f32) -> Option<f64> {
    let first = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
    let last = u64::from_le_bytes(bytes.get(8..16)?.try_into().ok()?);
    let ms = last.checked_sub(first)? as f64 * f64::from(period) / 1_000_000.;
    (ms.is_finite() && ms > 0.).then_some(ms)
}
impl Timer {
    fn new(gpu: &GraphicsDevice) -> Self {
        let buffer = |usage| {
            gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("2D queue timing"),
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            queries: gpu.device.create_query_set(&horizon_gpu::QuerySetDescriptor {
                label: Some("2D queue interval"),
                ty: horizon_gpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: buffer(horizon_gpu::BufferUsages::QUERY_RESOLVE | horizon_gpu::BufferUsages::COPY_SRC),
            staging: buffer(horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ),
            pending: None,
        }
    }
    fn marker(&self, encoder: &mut horizon_gpu::CommandEncoder, start: bool) {
        // Pass boundaries work with WebGPU's timestamp-query alone.
        drop(encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor {
            label: Some("2D timing marker"),
            timestamp_writes: Some(horizon_gpu::ComputePassTimestampWrites {
                query_set: &self.queries,
                beginning_of_pass_write_index: (!start).then_some(1),
                end_of_pass_write_index: start.then_some(0),
            }),
        }));
    }
    fn read(&mut self, gpu: &GraphicsDevice) -> Option<f64> {
        let mut result = None;
        if let Some(rx) = &self.pending {
            #[cfg(not(target_arch = "wasm32"))]
            let _ = crate::graphics::poll(&gpu.device, horizon_gpu::PollType::Poll);
            match rx.try_recv() {
                Ok(true) => {
                    if let Ok(bytes) = self.staging.slice(..).get_mapped_range() {
                        result = milliseconds(&bytes, gpu.queue.get_timestamp_period());
                    }
                    self.staging.unmap();
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                _ => {}
            }
            self.pending = None;
        }
        result
    }
    fn begin(&self, gpu: &GraphicsDevice) {
        if self.pending.is_some() {
            return;
        }
        let mut encoder = gpu.encoder("begin queue interval");
        self.marker(&mut encoder, true);
        gpu.submit(encoder);
    }
    fn end(&mut self, gpu: &GraphicsDevice) {
        if self.pending.is_some() {
            return;
        }
        let mut encoder = gpu.encoder("end queue interval");
        self.marker(&mut encoder, false);
        encoder.resolve_query_set(&self.queries, 0..2, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.staging, 0, 16);
        gpu.submit(encoder);
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.staging
            .slice(..)
            .map_async(horizon_gpu::MapMode::Read, move |status| {
                let _ = tx.send(status.is_ok());
            });
    }
}
impl Probe {
    pub fn new(gpu: &GraphicsDevice, diagnostics: bool) -> Self {
        Self {
            timer: gpu
                .device
                .features()
                .contains(horizon_gpu::Features::TIMESTAMP_QUERY)
                .then(|| Timer::new(gpu)),
            report_at: diagnostics.then(|| Instant::now() + Duration::from_secs(1)),
            memory: None,
            latest: None,
            adaptive_sample: false,
            of_trial: false,
        }
    }

    /// One for a trial that waits for each frame and then reads its time with `frame_ms`.
    pub fn of_trial(gpu: &GraphicsDevice) -> Self {
        Self { of_trial: true, ..Self::new(gpu, false) }
    }

    /// The milliseconds of the frame that is done.
    pub fn frame_ms(&mut self, gpu: &GraphicsDevice) -> Option<f64> {
        self.timer.as_mut()?.read(gpu)
    }

    /// Whether it stays though the scale of the frame needs no times.
    pub fn stays(&self) -> bool {
        self.of_trial || self.diagnostics_enabled()
    }

    pub fn diagnostics_enabled(&self) -> bool {
        self.report_at.is_some()
    }

    pub fn invalidate_sample(&mut self) {
        self.adaptive_sample = false;
    }

    pub fn begin(
        &mut self,
        gpu: &GraphicsDevice,
        diagnostics: Option<&EngineDiagnostics>,
        eligible: bool,
    ) -> Option<f64> {
        let now = Instant::now();
        let sample = self.timer.as_mut().and_then(|t| t.read(gpu));
        if sample.is_some() {
            self.latest = sample;
        }
        let report = self.report_at.is_some_and(|at| now >= at);
        if report {
            self.memory = gpu
                .device
                .generate_allocator_report()
                .map(|r| r.total_allocated_bytes);
            let time = self
                .latest
                .map_or_else(|| "unavailable".into(), |v| format!("{v:.6}"));
            let bytes = self
                .memory
                .map_or_else(|| "unavailable".into(), |v| v.to_string());
            crate::capture::log(&format!("[Gpu] queue_ms={time} allocator_bytes={bytes}"));
            self.report_at = Some(now + Duration::from_secs(1));
        }
        if self.diagnostics_enabled()
            && (sample.is_some() || report)
            && let Some(d) = diagnostics
        {
            d.supply_gpu(GpuStats {
                frame_ms: self.latest,
                memory_bytes: self.memory,
                ..Default::default()
            });
        }
        if report {
            self.latest = None;
        }
        let pending = self.timer.as_ref().is_some_and(|t| t.pending.is_some());
        let completed = self.adaptive_interval(sample, pending, eligible);
        if let Some(t) = &self.timer {
            t.begin(gpu);
        }
        completed
    }

    // A late mapping belongs to the frame that submitted it, even if the
    // window has since detached and reattached. Never use the report cache.
    fn adaptive_interval(
        &mut self,
        sample: Option<f64>,
        pending: bool,
        eligible: bool,
    ) -> Option<f64> {
        let completed = sample.filter(|_| self.adaptive_sample && eligible);
        if !pending {
            self.adaptive_sample = eligible;
        } else if !eligible {
            self.invalidate_sample();
        }
        completed
    }
    pub fn end(&mut self, gpu: &GraphicsDevice) {
        if let Some(t) = &mut self.timer {
            t.end(gpu);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adaptive_intervals_reject_stale_reports_and_late_detached_results() {
        let mut probe = Probe {
            timer: None,
            report_at: None,
            memory: None,
            latest: Some(45.),
            adaptive_sample: false,
            of_trial: false,
        };
        assert!(!probe.diagnostics_enabled());
        assert_eq!(probe.adaptive_interval(None, false, true), None);
        assert_eq!(probe.adaptive_interval(None, true, true), None);
        assert_eq!(probe.adaptive_interval(Some(18.), false, true), Some(18.));
        assert_eq!(probe.adaptive_interval(None, true, false), None);
        assert_eq!(probe.adaptive_interval(None, true, true), None);
        assert_eq!(probe.adaptive_interval(Some(40.), false, true), None);
        probe.invalidate_sample();
        assert_eq!(probe.adaptive_interval(Some(39.), false, true), None);
        assert_eq!(probe.adaptive_interval(Some(12.), false, true), Some(12.));
    }

    #[test]
    fn duration_requires_an_ordered_pair_and_a_valid_clock() {
        let bytes = [10u64.to_le_bytes(), 510u64.to_le_bytes()].concat();
        assert_eq!(milliseconds(&bytes, 2.), Some(0.001));
        assert_eq!(milliseconds(&bytes, f32::NAN), None);
        assert_eq!(milliseconds(&bytes[..8], 1.), None);
        assert_eq!(milliseconds(&[0; 16], 1.), None);
    }
}
