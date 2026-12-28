use crate::AudioError;

/// How a [`BiquadFilter`] shapes what goes through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioFilterMode {
    /// Everything goes through as it is.
    #[default]
    None,
    /// What is above the cutoff is cut away (a muffled sound, the music under a menu).
    LowPass,
    /// What is below the cutoff is cut away (a thin, tinny sound).
    HighPass,
    /// Only what is around the cutoff is left.
    BandPass,
}

/// A stereo biquad filter on a bus or on the master output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadFilter {
    pub mode: AudioFilterMode,
    pub cutoff_hz: f32,
    /// How sharp the cutoff is, 0.707 for the flattest it goes without a bump.
    pub resonance: f32,
}

impl Default for BiquadFilter {
    fn default() -> Self {
        Self {
            mode: AudioFilterMode::None,
            cutoff_hz: 1000.0,
            resonance: std::f32::consts::FRAC_1_SQRT_2,
        }
    }
}

impl BiquadFilter {
    pub fn new(mode: AudioFilterMode, cutoff_hz: f32, resonance: f32) -> Self {
        Self {
            mode,
            cutoff_hz,
            resonance,
        }
    }

    fn validate(&self) -> Result<(), AudioError> {
        if !self.cutoff_hz.is_finite()
            || self.cutoff_hz <= 0.0
            || !self.resonance.is_finite()
            || self.resonance <= 0.0
        {
            return Err(AudioError::InvalidFormat(
                "a filter requires a cutoff and a resonance greater than 0.".into(),
            ));
        }
        Ok(())
    }
}

/// A stereo feedback delay on a bus or on the master output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EchoEffect {
    pub enabled: bool,
    /// Seconds between one repeat and the next, at most [`EchoEffect::MAX_DELAY`].
    pub delay_seconds: f32,
    /// How much of each repeat is fed back for the next one, below 1 so it dies away.
    pub feedback: f32,
    /// How loud the repeats are against what goes in.
    pub wet: f32,
}

impl EchoEffect {
    /// The longest delay there is room for.
    pub const MAX_DELAY: f32 = 10.0;

    /// How many frames the longest one takes at this rate.
    fn room(rate: u32) -> usize {
        (Self::MAX_DELAY * rate as f32).ceil() as usize + 1
    }

    fn validate(&self) -> Result<(), AudioError> {
        if !self.delay_seconds.is_finite()
            || self.delay_seconds < 0.0
            || !self.feedback.is_finite()
            || self.feedback < 0.0
            || !self.wet.is_finite()
            || self.wet < 0.0
        {
            return Err(AudioError::InvalidFormat(
                "an echo requires a delay, a feedback and a wet level of at least 0.".into(),
            ));
        }
        Ok(())
    }
}

impl Default for EchoEffect {
    fn default() -> Self {
        Self {
            enabled: false,
            delay_seconds: 0.25,
            feedback: 0.35,
            wet: 0.25,
        }
    }
}

/// A smooth peak limiter on the master output, in front of the final clipping: a peak over the threshold takes the
/// gain down at once and it comes back up over the release time, so loud moments are pressed down rather than clipped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LimiterEffect {
    pub enabled: bool,
    /// The level a peak is held to, above 0.
    pub threshold: f32,
    /// Milliseconds the gain takes to come back after a peak, above 0.
    pub release_ms: f32,
}

impl Default for LimiterEffect {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold: 0.95,
            release_ms: 50.0,
        }
    }
}

impl LimiterEffect {
    fn validate(&self) -> Result<(), AudioError> {
        if !self.threshold.is_finite()
            || self.threshold <= 0.0
            || !self.release_ms.is_finite()
            || self.release_ms <= 0.0
        {
            return Err(AudioError::InvalidFormat(
                "a limiter requires a threshold and a release greater than 0.".into(),
            ));
        }
        Ok(())
    }
}

/// The loudest level of the last block of output on each bus and on the whole, 0 to 1 (a bus can go over 1 before
/// the master clips it, a sum of loud sounds).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioPeaks {
    pub music: f32,
    pub effects: f32,
    pub interface: f32,
    pub master: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Coefficients {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coefficients {
    // The RBJ cookbook forms, constant 0 dB peak gain for the band pass
    fn of(filter: &BiquadFilter, rate: u32) -> Option<Self> {
        let rate = rate.max(1) as f32;
        let cutoff = filter.cutoff_hz.clamp(10.0, rate * 0.49);
        let w0 = 2.0 * std::f32::consts::PI * cutoff / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * filter.resonance.max(0.001));
        let (b0, b1, b2) = match filter.mode {
            AudioFilterMode::None => return None,
            AudioFilterMode::LowPass => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
            AudioFilterMode::HighPass => ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0),
            AudioFilterMode::BandPass => (alpha, 0.0, -alpha),
        };
        let a0 = 1.0 + alpha;
        Some(Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
        })
    }
}

/// Everything one bus (or the master) does to its sound: the filter, then the echo.
#[derive(Debug, Default)]
pub(crate) struct BusEffects {
    filter: BiquadFilter,
    echo: EchoEffect,
    coefficients: Option<Coefficients>,
    coefficients_rate: u32,
    // Transposed direct form II memory, a pair a channel
    memory: [[f32; 2]; 2],
    ring: Vec<f32>,
    ring_at: usize,
}

/// What the game wants a bus to do to its sound.
#[derive(Debug, Default)]
pub(crate) struct Chain {
    filter: Option<BiquadFilter>,
    echo: Option<EchoEffect>,
    is: (BiquadFilter, EchoEffect),
    /// The memory for an echo that begins, or none for one that ends.
    ring: Option<Vec<f32>>,
}

impl Chain {
    pub(crate) fn filter(&self) -> BiquadFilter {
        self.is.0
    }

    pub(crate) fn echo(&self) -> EchoEffect {
        self.is.1
    }

    pub(crate) fn set_filter(&mut self, filter: BiquadFilter) -> Result<(), AudioError> {
        filter.validate()?;
        self.is.0 = filter;
        self.filter = Some(filter);
        Ok(())
    }

    pub(crate) fn set_echo(&mut self, echo: EchoEffect, rate: u32) -> Result<(), AudioError> {
        echo.validate()?;
        if echo.enabled != self.is.1.enabled {
            self.ring = Some(if echo.enabled { vec![0.0; EchoEffect::room(rate) * 2] } else { Vec::new() });
        }
        self.is.1 = echo;
        self.echo = Some(echo);
        Ok(())
    }
}

/// What the game wants of all of them.
#[derive(Debug, Default)]
pub(crate) struct Wanted {
    pub(crate) buses: [Chain; 3],
    pub(crate) master: Chain,
    limiter: LimiterEffect,
    limiter_changed: bool,
}

impl Wanted {
    pub(crate) fn limiter(&self) -> LimiterEffect {
        self.limiter
    }

    pub(crate) fn set_limiter(&mut self, limiter: LimiterEffect) -> Result<(), AudioError> {
        limiter.validate()?;
        self.limiter = limiter;
        self.limiter_changed = true;
        Ok(())
    }
}

impl BusEffects {
    /// Does what is wanted from now on. `spent` gets the memory that isn't needed any more.
    fn take(&mut self, wanted: &mut Chain, spent: &mut impl FnMut(Vec<f32>)) {
        if let Some(filter) = wanted.filter.take() {
            self.filter = filter;
            self.coefficients_rate = 0;
            if filter.mode == AudioFilterMode::None {
                self.memory = [[0.0; 2]; 2];
            }
        }
        if let Some(echo) = wanted.echo.take() {
            self.echo = echo;
        }
        if let Some(ring) = wanted.ring.take() {
            spent(std::mem::replace(&mut self.ring, ring));
            self.ring_at = 0;
        }
    }

    pub(crate) fn echo_on(&self) -> bool {
        self.echo.enabled
    }

    pub(crate) fn is_active(&self) -> bool {
        self.echo.enabled || self.filter.mode != AudioFilterMode::None
    }

    /// Runs a block of interleaved stereo through the filter and the echo.
    pub(crate) fn process(&mut self, block: &mut [f32], rate: u32) {
        if self.filter.mode != AudioFilterMode::None {
            if self.coefficients_rate != rate {
                self.coefficients = Coefficients::of(&self.filter, rate);
                self.coefficients_rate = rate;
            }
            if let Some(c) = self.coefficients {
                for frame in block.chunks_exact_mut(2) {
                    for (channel, sample) in frame.iter_mut().enumerate() {
                        let z = &mut self.memory[channel];
                        let input = *sample;
                        let out = c.b0 * input + z[0];
                        z[0] = c.b1 * input - c.a1 * out + z[1];
                        z[1] = c.b2 * input - c.a2 * out;
                        *sample = if out.is_finite() { out } else { 0.0 };
                    }
                }
            }
        }

        if self.echo.enabled {
            let delay = (self.echo.delay_seconds.min(EchoEffect::MAX_DELAY) * rate as f32).round() as usize;
            let delay = delay.max(1);
            let room = EchoEffect::room(rate);
            if self.ring.len() != room * 2 {
                self.ring = vec![0.0; room * 2];
                self.ring_at = 0;
            }
            let feedback = self.echo.feedback.min(0.98);
            let wet = self.echo.wet;
            for frame in block.chunks_exact_mut(2) {
                let read = (self.ring_at + room - delay.min(room - 1)) % room;
                let (dl, dr) = (self.ring[read * 2], self.ring[read * 2 + 1]);
                let (l, r) = (frame[0], frame[1]);
                self.ring[self.ring_at * 2] = l + dl * feedback;
                self.ring[self.ring_at * 2 + 1] = r + dr * feedback;
                self.ring_at = (self.ring_at + 1) % room;
                frame[0] = l + dl * wet;
                frame[1] = r + dr * wet;
            }
        }
    }
}

/// The effects of every bus and of the master, the limiter that closes the master, and the buffers a block is mixed
/// into when a bus has something done to it.
#[derive(Debug, Default)]
pub(crate) struct Effects {
    pub(crate) buses: [BusEffects; 3],
    pub(crate) master: BusEffects,
    limiter: LimiterEffect,
    limiter_gain: f32,
    pub(crate) scratch: Vec<Vec<f32>>,
}

impl Effects {
    pub(crate) fn with_room_for(floats: usize) -> Self {
        Self { scratch: (0..3).map(|_| Vec::with_capacity(floats)).collect(), ..Self::default() }
    }

    pub(crate) fn take(&mut self, wanted: &mut Wanted, mut spent: impl FnMut(Vec<f32>)) {
        for (bus, wanted) in self.buses.iter_mut().zip(&mut wanted.buses) {
            bus.take(wanted, &mut spent);
        }
        self.master.take(&mut wanted.master, &mut spent);
        if std::mem::take(&mut wanted.limiter_changed) {
            self.limiter = wanted.limiter;
            self.limiter_gain = 1.0;
        }
    }

    pub(crate) fn any_active(&self) -> bool {
        self.limiter.enabled || self.master.is_active() || self.buses.iter().any(BusEffects::is_active)
    }

    /// Whether an echo may still be ringing after everything that played has stopped.
    pub(crate) fn any_echo(&self) -> bool {
        self.master.echo_on() || self.buses.iter().any(BusEffects::echo_on)
    }

    /// Zeroed buffers for the three buses, `len` floats each.
    pub(crate) fn take_scratch(&mut self, len: usize) -> Vec<Vec<f32>> {
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.resize_with(3, Vec::new);
        for buffer in &mut scratch {
            buffer.clear();
            buffer.resize(len, 0.0);
        }
        scratch
    }

    /// Presses a block of the master down to the limiter's threshold.
    pub(crate) fn limit(&mut self, block: &mut [f32], rate: u32) {
        if !self.limiter.enabled {
            return;
        }
        if !(self.limiter_gain > 0.0 && self.limiter_gain <= 1.0) {
            self.limiter_gain = 1.0;
        }
        let threshold = self.limiter.threshold;
        let release = 1.0 - (-1.0 / (self.limiter.release_ms * 0.001 * rate.max(1) as f32)).exp();
        for frame in block.chunks_exact_mut(2) {
            let peak = frame[0].abs().max(frame[1].abs());
            if peak.is_finite() && peak * self.limiter_gain > threshold {
                self.limiter_gain = threshold / peak;
            } else {
                self.limiter_gain += (1.0 - self.limiter_gain) * release;
            }
            frame[0] *= self.limiter_gain;
            frame[1] *= self.limiter_gain;
        }
    }
}

pub(crate) fn peak_of(block: &[f32]) -> f32 {
    block
        .iter()
        .fold(0.0f32, |peak, s| if s.is_finite() { peak.max(s.abs()) } else { peak })
}
