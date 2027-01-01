//! Rotate two HUD-free color planes. Only the first draw of a new
//! history is held as a reference without synthesizing a midpoint.
use super::*;

#[derive(Default)]
struct History {
    last: Option<f64>,
    reset: bool,
}

impl History {
    fn pair(&mut self, time: f64, cut: bool) -> Option<(f32, bool)> {
        let previous = std::mem::replace(&mut self.last, time.is_finite().then_some(time));
        let delta = previous.map_or(0., |t| time - t);
        // A paused or very late frame is a new starting point. A large
        // extrapolation from its predecessor is visible as a double edge.
        if cut || !(0.000_1..=1. / 24.).contains(&delta) {
            self.reset = true;
            return None;
        }
        Some((delta as f32, std::mem::take(&mut self.reset)))
    }
}

struct Pair {
    fx: gpu::MetalFxInterpolator,
    previous: gpu::TextureView,
    previous_group: gpu::BindGroup,
    middle: gpu::TextureView,
    middle_group: gpu::BindGroup,
    history: History,
}

impl Pair {
    fn new(gpu: &GraphicsDevice, layers: &Layers, scaler: &gpu::MetalFxScaler) -> gpu::VideoResult<Self> {
        let fx = gpu.device.create_metal_fx_interpolator(scaler, layers.format)?;
        let previous = Layers::plane(
            gpu,
            layers.size,
            layers.format,
            "Previous real frame",
            gpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let middle = Layers::plane(
            gpu,
            layers.size,
            gpu::TextureFormat::Rgba16Float,
            "MetalFX midpoint",
            gpu::TextureUsages::STORAGE_BINDING,
        );
        let previous_group = layers.bind(gpu, &previous);
        let middle_group = layers.bind(gpu, &middle);
        Ok(Self { fx, previous, previous_group, middle, middle_group, history: History::default() })
    }

    fn rotate(&mut self, layers: &mut Layers) {
        std::mem::swap(&mut self.previous, &mut layers.scene);
        std::mem::swap(&mut self.previous_group, &mut layers.group);
    }

    fn midpoint(
        &mut self,
        gpu: &GraphicsDevice,
        layers: &Layers,
        guides: &gpu::MetalFxMotion,
        time: f64,
    ) -> gpu::VideoResult<Option<Duration>> {
        let Some((delta, reset)) = self.history.pair(time, guides.reset) else { return Ok(None) };
        let mut encoder = gpu.encoder("MetalFX frame interpolation");
        let receipt = encoder.interpolate_metal_fx(
            &self.fx,
            guides,
            self.previous.texture(),
            layers.scene.texture(),
            self.middle.texture(),
            delta,
            reset,
        )?;
        gpu.submit(encoder);
        receipt.result().unwrap_or(Err(gpu::VideoError::MetalFxSetup))?;
        // Let the display quantize to its refresh grid. Leave 10% tolerance
        // so slight jitter does not become a whole additional refresh period.
        Ok(Some(Duration::from_secs_f32(0.45 * delta)))
    }
}

#[derive(Default)]
pub(super) struct Metal {
    pair: Option<Box<Pair>>,
    rejected: Option<(gpu::MetalFxScaler, gpu::TextureFormat)>,
    pub(super) pending: Option<Duration>,
}

impl Metal {
    /// Choose the write plane before drawing. No full-image copy is needed.
    pub(super) fn prepare(&mut self, gpu: &GraphicsDevice, layers: &mut Layers, guides: &gpu::MetalFxMotion) {
        self.pending = None;
        if let Some(pair) = &mut self.pair
            && pair.fx.matches(&guides.scaler, layers.format)
        {
            pair.rotate(layers);
            return;
        }
        self.pair = None;
        if self
            .rejected
            .as_ref()
            .is_some_and(|(s, format)| *format == layers.format && s.shares_history(&guides.scaler))
        {
            return;
        }
        self.rejected = None;
        match Pair::new(gpu, layers, &guides.scaler) {
            Ok(pair) => self.pair = Some(Box::new(pair)),
            Err(_) => self.rejected = Some((guides.scaler.clone(), layers.format)),
        }
    }

    pub(super) fn compose(
        &mut self,
        gpu: &GraphicsDevice,
        layers: &Layers,
        guides: &gpu::MetalFxMotion,
        time: f64,
        view: &gpu::TextureView,
        report: &mut PresentationReport,
    ) {
        // The real plane remains untouched even if Metal refuses an encode.
        let result =
            self.pair.as_mut().ok_or(gpu::VideoError::MetalFxSetup).and_then(|p| p.midpoint(gpu, layers, guides, time));
        let mut encoder = gpu.encoder("Compose MetalFX with the game HUD");
        match result {
            Ok(Some(interval)) => {
                self.pending = Some(interval);
                let pair = self.pair.as_ref().unwrap();
                layers.compose(&mut encoder, view, &pair.middle_group);
                report.extra_configured = 1;
            }
            Ok(None) => {
                layers.compose(&mut encoder, view, &layers.group);
                report.unavailable = Some("Waiting for two consecutive game frames");
            }
            Err(_) => {
                self.pair = None;
                self.rejected = Some((guides.scaler.clone(), layers.format));
                layers.compose(&mut encoder, view, &layers.group);
                report.unavailable = Some("MetalFX declined the frame size or texture layout");
            }
        }
        gpu.submit(encoder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_consecutive_real_frames_produce_a_midpoint() {
        let mut h = History::default();
        assert_eq!(h.pair(0., false), None);
        assert_eq!(h.pair(0.020, false), Some((0.020, true)));
        assert_eq!(h.pair(0.040, false), Some((0.020, false)));
        assert_eq!(h.pair(0.060, true), None);
        assert_eq!(h.pair(0.080, false), Some((0.020, true)));
        assert_eq!(h.pair(0.080, false), None);
        assert_eq!(h.pair(0.079, false), None);
        assert_eq!(h.pair(0.150, false), None);
        assert_eq!(h.pair(f64::NAN, false), None);
        assert_eq!(h.pair(0.168, false), None);
        assert_eq!(h.pair(0.180, false), Some((0.012, true)));
    }
}
