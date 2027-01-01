//! Opt-in capture of presented frames, a timed quit, a vsync override and loop
//! statistics, the way the C# engine takes them from `HORIZON_SCREENSHOT`,
//! `HORIZON_VSYNC` and `HORIZON_LOG_LOOPS`.
//!
//! Nothing here costs anything until it is asked for. A frame is read back from
//! the surface only when a scene or a [`CaptureOptions`] schedule requests one,
//! and the surface gains copy usage only then. The readback itself is portable;
//! writing a PNG file is native only.
//!
//! | Environment                      | Command line                    | Effect                                        |
//! | -------------------------------- | ------------------------------- | --------------------------------------------- |
//! | `HORIZON_SCREENSHOT=f.png@3`     | `--shot f.png --after 3`        | one picture of the frame at 3 seconds         |
//! | `HORIZON_SCREENSHOT=f.png@3+8x.5`| `--shots 8 --every 0.5`         | eight, numbered, half a second apart          |
//! | `HORIZON_QUIT_AFTER=10`          | `--quit-after 10`               | leave at 10 seconds                           |
//! | `HORIZON_VSYNC=off`              | `--vsync off`                   | vsync on or off whatever the program said     |
//! | `HORIZON_LOG_LOOPS=5`            | `--log-loops 5`                 | per-loop statistics every 5 seconds           |
//! | `HORIZON_WINDOW_SIZE=1920x1080`  |                                 | the window's size whatever the program said   |
//! | `HORIZON_FRAME_LOG=frames.csv`   |                                 | a table with every frame, written at the end  |
//! | `HORIZON_TIME_STEPS=on`          |                                 | GPU times there and per pass in `.passes.csv` |
//! | `HORIZON_FRAME_TIME=0.0333`      |                                 | every frame counts as that long, for films    |
//! | `HORIZON_FILM_SOUND=f.wav`       |                                 | what is heard during the pictures of a film   |
//! | `HORIZON_DEBUG_VIEW=culling`     |                                 | what 3D scenes show, as in HIDL               |
//! | `HORIZON_COUNT_CULLING=on`       |                                 | counts what is culled, in `.culling.csv`      |
//! | `HORIZON_CULLING=off`            |                                 | no culling, or `frustum` or `occlusion` alone |
//! | `HORIZON_FREEZE_CULLING=3`       |                                 | culls as at 3 seconds from then on            |
//!
//! `--shot` with no `HORIZON_SCREENSHOT` leaves the program once its last
//! picture is written, as a picture taken unattended is the whole run. The
//! environment form keeps running, as in C#.
use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;
use web_time::Instant;

use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::SceneCommands;
use crate::graphics::GraphicsDevice;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("can't read back the surface: {0}")]
    Unsupported(String),
    #[error("GPU readback failed: {0}")]
    Readback(String),
    #[error("can't save the image to {path}: {message}")]
    Write { path: PathBuf, message: String },
    #[error("images can't be saved to a file in the browser")]
    NoFiles,
}

/// What the window showed in one frame: RGBA8 rows, top row first, fully opaque.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
impl Capture {
    /// Writes the picture as a PNG, creating the folders on its way.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_png(&self, path: impl AsRef<std::path::Path>) -> Result<(), CaptureError> {
        let path = path.as_ref();
        let fail = |message: String| CaptureError::Write {
            path: path.to_path_buf(),
            message,
        };
        if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder).map_err(|e| fail(e.to_string()))?;
        }
        image::save_buffer(
            path,
            &self.rgba,
            self.width,
            self.height,
            image::ColorType::Rgba8,
        )
        .map_err(|e| fail(e.to_string()))
    }
}

/// Where a captured frame goes.
pub(crate) enum Sink {
    File(PathBuf),
    Pixels(Box<dyn FnOnce(Result<Capture, CaptureError>) + Send>),
}
impl Sink {
    fn fail(self, error: CaptureError) {
        match self {
            Self::File(_) => log(&format!("[Capture] {error}")),
            Self::Pixels(done) => done(Err(error)),
        }
    }
    fn deliver(self, capture: Capture) {
        match self {
            Self::Pixels(done) => done(Ok(capture)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(path) => match capture.save_png(&path) {
                Ok(()) => log(&format!(
                    "[Capture] Screenshot saved to {}",
                    path.display()
                )),
                Err(error) => log(&format!("[Capture] {error}")),
            },
            #[cfg(target_arch = "wasm32")]
            Self::File(_) => log(&format!("[Capture] {}", CaptureError::NoFiles)),
        }
    }
}

impl SceneCommands {
    /// Saves what the window shows at the end of this frame as a PNG, written off
    /// the render loop. A browser has no files and logs an error instead.
    pub fn capture_screenshot(&mut self, path: impl Into<PathBuf>) {
        self.captures.push(Sink::File(path.into()));
        self.request_redraw();
    }
    /// Hands what the window shows at the end of this frame to `done`, for a tool
    /// that wants the pixels rather than a file. `done` may run on another thread,
    /// during this frame or a later one.
    pub fn capture_pixels(
        &mut self,
        done: impl FnOnce(Result<Capture, CaptureError>) + Send + 'static,
    ) {
        self.captures.push(Sink::Pixels(Box::new(done)));
        self.request_redraw();
    }
}

/// For a program that draws the frames of its engine itself, without a window, as one that films does.
impl crate::GameEngine {
    /// Whether the scene asked for the pixels of a frame.
    pub fn wants_capture(&self) -> bool {
        !self.scenes.commands.captures.is_empty()
    }
    /// Hands the frame that was drawn to everything that asked for one.
    pub fn deliver_capture(&mut self, frame: &Capture) {
        for sink in std::mem::take(&mut self.scenes.commands.captures) {
            sink.deliver(frame.clone());
        }
    }
}

/// A picture, or a numbered series of them, taken when the program has run for
/// `at` seconds. A series is numbered before the extension: `shot_000.png`.
#[derive(Clone, Debug, PartialEq)]
pub struct ShotPlan {
    pub path: PathBuf,
    /// Seconds the program has run before the first picture.
    pub at: f64,
    /// How many pictures, one when it isn't a series.
    pub count: u32,
    /// Seconds between the pictures of a series.
    pub every: f64,
}
impl ShotPlan {
    pub fn new(path: impl Into<PathBuf>, at: f64) -> Self {
        Self {
            path: path.into(),
            at,
            count: 1,
            every: 0.,
        }
    }
    /// `file.png@3` for one at three seconds, `file.png@3+8x0.5` for eight half a
    /// second apart from three seconds on. Seconds default to 2, as in C#.
    pub fn parse(spec: &str) -> Self {
        let (path, when) = match spec.rfind('@') {
            Some(at) if at > 0 => (&spec[..at], &spec[at + 1..]),
            _ => (spec, "2"),
        };
        let (start, series) = when.split_once('+').unwrap_or((when, ""));
        let mut plan = Self::new(path, start.trim().parse().unwrap_or(2.));
        if let Some((count, every)) = series.split_once('x')
            && let (Ok(count), Ok(every)) = (count.trim().parse::<u32>(), every.trim().parse())
        {
            plan.count = count.max(1);
            plan.every = every;
        }
        plan
    }
    fn path_of(&self, index: u32) -> PathBuf {
        if self.count <= 1 {
            return self.path.clone();
        }
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let name = match self.path.extension() {
            Some(ext) => format!("{stem}_{index:03}.{}", ext.to_string_lossy()),
            None => format!("{stem}_{index:03}"),
        };
        self.path.with_file_name(name)
    }
}

/// What an unattended run asks of the engine. Read from the environment by
/// [`GameEngine::new`](crate::GameEngine::new), then changed with
/// [`GameEngine::with_capture`](crate::GameEngine::with_capture).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaptureOptions {
    pub screenshots: Option<ShotPlan>,
    /// Leave once the last scheduled picture is written.
    pub quit_after_shots: bool,
    /// Leave once the program has run this many seconds.
    pub quit_after: Option<f64>,
    /// Vsync on or off whatever the window configuration said.
    pub vsync: Option<bool>,
    /// Seconds between loop statistics in the log.
    pub log_loops_every: Option<f64>,
    /// Every frame counts as this many seconds, however long it took. A film of
    /// single pictures moves evenly then, though saving them holds the game up.
    pub frame_time: Option<f64>,
    /// Where the sound goes that belongs to the pictures, from the first of them to the last. No device plays it, and it is as
    /// long as `frame_time` says, so without that there is none. Without pictures it is the sound of the whole run.
    pub film_sound: Option<PathBuf>,
    /// The size of the window whatever its configuration said, in units of the display's scale as there.
    pub window_size: Option<[u32; 2]>,
    /// Where a table with the times of every frame goes when the program ends.
    pub frame_log: Option<PathBuf>,
    /// Has the steps of a 3D scene timed on the card. Each then ends before the next one starts, so a frame takes longer.
    pub time_steps: bool,
    /// Counts in every frame what culling leaves out of the view and why, for the table beside `frame_log`. A frame takes longer with
    /// it.
    pub count_culling: bool,
    /// What every 3D scene shows in place of the lit image, by the names that `pipeline3d.debug_view` takes.
    pub debug_view: Option<String>,
    /// Whether frustum culling and occlusion culling are off, to see that an image is the same without them.
    pub without_culling: [bool; 2],
    /// From which second of a scene on culling stays with the camera that it has then.
    pub freeze_culling: Option<f64>,
}
impl CaptureOptions {
    /// Reads `HORIZON_SCREENSHOT`, `HORIZON_QUIT_AFTER`, `HORIZON_VSYNC`,
    /// `HORIZON_LOG_LOOPS`, `HORIZON_FRAME_LOG`, `HORIZON_TIME_STEPS`, `HORIZON_COUNT_CULLING`,
    /// `HORIZON_DEBUG_VIEW`, `HORIZON_CULLING` (`off`, or `frustum` or `occlusion` for one alone),
    /// `HORIZON_FREEZE_CULLING`, `HORIZON_WINDOW_SIZE`,
    /// `HORIZON_FRAME_TIME` and `HORIZON_FILM_SOUND`. Nothing is read in a browser.
    pub fn from_env() -> Self {
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Self {
            screenshots: var("HORIZON_SCREENSHOT").map(|spec| ShotPlan::parse(&spec)),
            quit_after_shots: false,
            quit_after: var("HORIZON_QUIT_AFTER").and_then(|v| positive(&v)),
            vsync: var("HORIZON_VSYNC").and_then(|v| parse_switch(&v)),
            log_loops_every: var("HORIZON_LOG_LOOPS").and_then(|v| positive(&v)),
            frame_time: var("HORIZON_FRAME_TIME").and_then(|v| positive(&v)),
            film_sound: var("HORIZON_FILM_SOUND").map(PathBuf::from),
            window_size: var("HORIZON_WINDOW_SIZE").and_then(|v| parse_size(&v)),
            frame_log: var("HORIZON_FRAME_LOG").map(PathBuf::from),
            time_steps: var("HORIZON_TIME_STEPS").and_then(|v| parse_switch(&v)).unwrap_or(false),
            count_culling: var("HORIZON_COUNT_CULLING").and_then(|v| parse_switch(&v)).unwrap_or(false),
            debug_view: var("HORIZON_DEBUG_VIEW"),
            without_culling: match var("HORIZON_CULLING").as_deref() {
                Some("off") => [true; 2],
                Some("frustum") => [false, true],
                Some("occlusion") => [true, false],
                _ => [false; 2],
            },
            freeze_culling: var("HORIZON_FREEZE_CULLING").and_then(|v| positive(&v)),
        }
    }
    /// Takes the options a command line carries over the ones already set:
    /// `--shot <png> [--after <s>] [--shots <n> --every <s>] [--quit-after <s>]
    /// [--vsync on|off] [--log-loops <s>]`. Anything else is left for the program.
    pub fn with_args<I>(mut self, args: I) -> Self
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let args: Vec<_> = args.into_iter().collect();
        let value = |flag: &str| {
            let at = args.iter().position(|a| a.as_ref() == flag)?;
            args.get(at + 1).map(|v| v.as_ref().to_owned())
        };
        let number = |flag: &str| value(flag).and_then(|v| v.parse::<f64>().ok());
        if let Some(path) = value("--shot") {
            let mut plan = ShotPlan::new(path, number("--after").unwrap_or(5.));
            if let Some(count) = number("--shots") {
                plan.count = (count as u32).max(1);
                plan.every = number("--every").unwrap_or(1.);
            }
            self.screenshots = Some(plan);
            self.quit_after_shots = true;
        }
        let seconds = |flag: &str| number(flag).filter(|v| *v > 0.);
        self.quit_after = seconds("--quit-after").or(self.quit_after);
        self.vsync = value("--vsync")
            .and_then(|v| parse_switch(&v))
            .or(self.vsync);
        self.log_loops_every = seconds("--log-loops").or(self.log_loops_every);
        self
    }
    /// One picture after `seconds`, and then leave.
    pub fn screenshot(mut self, path: impl Into<PathBuf>, seconds: f64) -> Self {
        self.screenshots = Some(ShotPlan::new(path, seconds));
        self.quit_after_shots = true;
        self
    }
    pub fn quit_after(mut self, seconds: f64) -> Self {
        self.quit_after = Some(seconds);
        self
    }
    pub fn vsync(mut self, on: bool) -> Self {
        self.vsync = Some(on);
        self
    }
    pub fn log_loops_every(mut self, seconds: f64) -> Self {
        self.log_loops_every = Some(seconds);
        self
    }
}

fn positive(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| *v > 0.)
}
fn parse_size(text: &str) -> Option<[u32; 2]> {
    let (width, height) = text.split_once('x')?;
    let size = [width.trim().parse().ok()?, height.trim().parse().ok()?];
    size.iter().all(|side| (1..=16_384).contains(side)).then_some(size)
}
#[test]
fn a_window_size_is_two_numbers() {
    assert_eq!(parse_size("1920x1080"), Some([1920, 1080]));
    assert_eq!([parse_size("1920"), parse_size("0x1080"), parse_size("ax1")], [None; 3]);
}
fn parse_switch(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "off" | "0" | "false" => Some(false),
        "on" | "1" | "true" => Some(true),
        _ => None,
    }
}

/// Turns the options into requests as the program runs.
pub(crate) struct Schedule {
    options: CaptureOptions,
    taken: u32,
    next_at: f64,
    /// Since when a picture is due that waits for shaders.
    late_since: Option<f64>,
    /// The picture of this frame belongs to the film, whether it is saved or lies between two that are.
    is_filmed: bool,
    /// The film hasn't begun yet. Whoever renders the frames without a window says when.
    pub(crate) is_before: bool,
}
impl Schedule {
    pub(crate) fn new(options: CaptureOptions) -> Self {
        let next_at = options.screenshots.as_ref().map_or(0., |p| p.at);
        Self {
            options,
            taken: 0,
            next_at,
            late_since: None,
            is_filmed: false,
            is_before: false,
        }
    }
    pub(crate) fn options(&self) -> &CaptureOptions {
        &self.options
    }
    /// Absolute engine runtime in seconds. The host feeds unclamped elapsed time into
    /// runtime, even when simulation catch-up is limited or paused.
    pub(crate) fn deadline(&self) -> Option<f64> {
        let shot = self
            .options
            .screenshots
            .as_ref()
            .filter(|plan| self.taken < plan.count)
            .map(|_| self.next_at);
        shot.into_iter()
            .chain(self.options.quit_after)
            .filter(|t| t.is_finite())
            .reduce(f64::min)
    }
    /// Whether what is heard in this frame belongs to the film, once it has advanced.
    #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
    pub(crate) fn is_filmed(&self) -> bool {
        self.is_filmed
    }
    /// Whether the last picture was asked for.
    pub(crate) fn has_all_pictures(&self) -> bool {
        self.options.screenshots.as_ref().is_some_and(|plan| self.taken >= plan.count)
    }
    /// Whether pictures at set times are still to come.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn awaits_pictures(&self) -> bool {
        self.options.screenshots.as_ref().is_some_and(|plan| self.taken < plan.count)
    }
    /// Asks for what is due at `runtime` seconds into the run. A picture waits while the scene `lacks` things whose shaders are still being
    /// compiled, or it would show a scene without its fog or glass. In a film each frame has its time, and whoever writes it waits.
    pub(crate) fn advance(&mut self, runtime: f64, lacks: bool, commands: &mut SceneCommands) {
        const PATIENCE: f64 = 60.;
        let is_over = self.has_all_pictures();
        if lacks && !is_over && runtime >= self.next_at && self.options.frame_time.is_none() {
            let since = *self.late_since.get_or_insert(runtime);
            if runtime - since < PATIENCE {
                self.next_at = runtime;
                return commands.request_redraw();
            }
            log(&format!("[Capture] After {PATIENCE:.0} s this image is taken without effects whose shaders are still being compiled."));
        }
        self.late_since = None;
        if let Some(plan) = &self.options.screenshots
            && self.taken < plan.count
            && runtime >= self.next_at
        {
            // The presenter drains these after this tick. Avoid scheduling an extra
            // immediate frame that would mask the next actual deadline.
            commands.captures.push(Sink::File(plan.path_of(self.taken)));
            self.taken += 1;
            self.next_at += plan.every;
            if self.taken == plan.count && self.options.quit_after_shots {
                commands.exit();
            }
        }
        self.is_filmed = !is_over && !self.is_before && (self.taken > 0 || self.options.screenshots.is_none());
        if self
            .options
            .quit_after
            .is_some_and(|after| runtime >= after)
        {
            commands.exit();
        }
        if !commands.exit
            && let Some(at) = self.deadline()
        {
            let delay = (at - runtime).clamp(0., 86400.);
            commands.request_redraw_after(Duration::from_secs_f64(delay));
        }
    }
}

/// Reads frames back from a surface. Held by the presenter, idle unless asked.
#[derive(Default)]
pub(crate) struct Readbacks {
    #[cfg(not(target_arch = "wasm32"))]
    in_flight: Arc<AtomicUsize>,
}

/// Byte order of the texels a surface presents.
#[derive(Clone, Copy)]
enum Order {
    Rgba,
    Bgra,
    Float { linear: bool },
}
#[test]
fn float_capture_distinguishes_display_transfer_and_row_padding() {
    // Half floats 0.5, 1, 2, 0 followed by padding.
    let bytes = [0, 56, 0, 60, 0, 64, 0, 0, 1, 2, 3, 4].repeat(2);
    for (linear, red) in [(true, 188), (false, 128)] {
        assert_eq!(
            unpad(&bytes, 1, 2, 12, Order::Float { linear }),
            [red, 255, 255, 255].repeat(2)
        );
    }
}

impl Order {
    fn of(format: horizon_gpu::TextureFormat) -> Option<Self> {
        use horizon_gpu::TextureFormat as F;
        match format {
            F::Rgba8Unorm | F::Rgba8UnormSrgb => Some(Self::Rgba),
            F::Rgba16Float => Some(Self::Float { linear: true }),
            F::Bgra8Unorm | F::Bgra8UnormSrgb => Some(Self::Bgra),
            _ => None,
        }
    }
}

impl Readbacks {
    /// Whether the surface of `adapter` can be copied from.
    pub(crate) fn supported(surface: &horizon_gpu::Surface<'_>, adapter: &horizon_gpu::Adapter) -> bool {
        surface
            .get_capabilities(adapter)
            .usages
            .contains(horizon_gpu::TextureUsages::COPY_SRC)
    }
    /// Fails every sink. For a surface that cannot be read back.
    pub(crate) fn refuse(sinks: Vec<Sink>, error: impl Fn() -> CaptureError) {
        for sink in sinks {
            sink.fail(error());
        }
    }
    /// Copies `texture`, the frame about to be presented, and delivers it to the
    /// sinks once the GPU has finished. Submit before presenting.
    pub(crate) fn start(
        &self,
        gpu: &GraphicsDevice,
        texture: &horizon_gpu::Texture,
        sinks: Vec<Sink>,
        space: horizon_gpu::SurfaceColorSpace,
    ) {
        let Some(order) = Order::of(texture.format()) else {
            let name = format!("{:?}", texture.format());
            return Self::refuse(sinks, || CaptureError::Unsupported(name.clone()));
        };
        let (width, height) = (texture.width(), texture.height());
        let (order, stride) = match order {
            Order::Float { .. } => (
                Order::Float {
                    linear: space == horizon_gpu::SurfaceColorSpace::ExtendedSrgbLinear,
                },
                width * 8,
            ),
            _ => (order, width * 4),
        };
        let aligned = stride.next_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let size = u64::from(aligned) * u64::from(height);
        if size > gpu.device.limits().max_buffer_size {
            return Self::refuse(sinks, || {
                CaptureError::Unsupported(format!("{width}x{height} exceeds the maximum buffer size"))
            });
        }
        let staging = Arc::new(gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("Horizon capture"),
            size,
            usage: horizon_gpu::BufferUsages::COPY_DST | horizon_gpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        }));
        let mut encoder = gpu.encoder("Horizon capture");
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            horizon_gpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: horizon_gpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(aligned),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        gpu.submit(encoder);
        #[cfg(not(target_arch = "wasm32"))]
        self.in_flight.fetch_add(sinks.len(), Ordering::SeqCst);
        #[cfg(not(target_arch = "wasm32"))]
        let in_flight = self.in_flight.clone();
        let buffer = staging.clone();
        staging
            .slice(..)
            .map_async(horizon_gpu::MapMode::Read, move |result| {
                let count = sinks.len();
                match result.map_err(|e| e.to_string()).and_then(|()| {
                    let bytes = buffer
                        .slice(..)
                        .get_mapped_range()
                        .map_err(|e| e.to_string())?;
                    Ok(unpad(&bytes, width, height, aligned, order))
                }) {
                    Ok(rgba) => {
                        let capture = Capture {
                            width,
                            height,
                            rgba,
                        };
                        buffer.unmap();
                        for sink in sinks {
                            sink.deliver(capture.clone());
                        }
                    }
                    Err(message) => {
                        for sink in sinks {
                            sink.fail(CaptureError::Readback(message.clone()));
                        }
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                in_flight.fetch_sub(count, Ordering::SeqCst);
                #[cfg(target_arch = "wasm32")]
                let _ = count;
            });
        self.poll(gpu);
    }
    /// Lets finished readbacks deliver, without waiting for the rest.
    pub(crate) fn poll(&self, gpu: &GraphicsDevice) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.in_flight.load(Ordering::SeqCst) > 0 {
            let _ = crate::graphics::poll(&gpu.device, horizon_gpu::PollType::Poll);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = gpu;
    }
    /// Waits for every readback started, so a file is on disk before the program
    /// leaves. A browser's complete by themselves.
    pub(crate) fn finish(&self, gpu: &GraphicsDevice) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let give_up = Instant::now() + Duration::from_secs(30);
            while self.in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < give_up {
                let _ = crate::graphics::poll(&gpu.device, horizon_gpu::PollType::Poll);
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = gpu;
    }
}

/// Rows without the transfer padding, as opaque RGBA.
fn unpad(bytes: &[u8], width: u32, height: u32, aligned: u32, order: Order) -> Vec<u8> {
    let stride = width as usize * 4;
    let mut rgba = Vec::with_capacity(stride * height as usize);
    for row in bytes.chunks_exact(aligned as usize).take(height as usize) {
        match order {
            Order::Float { linear: true } => {
                let start = rgba.len();
                rgba.resize(start + stride, 0);
                horizon_graphics::convert_rgba16f_to_srgb8(&row[..stride * 2], &mut rgba[start..]);
            }
            Order::Float { linear: false } => {
                rgba.extend(row[..stride * 2].chunks_exact(2).map(|pair| {
                    let v = horizon_graphics::half_to_f32(u16::from_le_bytes([pair[0], pair[1]]));
                    (v.clamp(0., 1.) * 255.).round() as u8
                }));
            }
            _ => rgba.extend_from_slice(&row[..stride]),
        }
    }
    for texel in rgba.chunks_exact_mut(4) {
        if matches!(order, Order::Bgra) {
            texel.swap(0, 2);
        }
        texel[3] = 255;
    }
    rgba
}

/// Which loop a duration belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loop {
    /// A whole frame of the host: simulation, drawing, presenting.
    Render,
    /// Scene and world updates.
    Update,
    /// Fixed steps.
    Fixed,
    /// Recording the frame's draw commands.
    Draw,
}
impl Loop {
    const ALL: [Self; 4] = [Self::Render, Self::Update, Self::Fixed, Self::Draw];
    fn name(self) -> &'static str {
        match self {
            Self::Render => "Render",
            Self::Update => "Update",
            Self::Fixed => "Fixed",
            Self::Draw => "Draw",
        }
    }
}

/// Times an interval only when statistics are on.
pub(crate) struct Lap(Option<Instant>);
impl Lap {
    pub(crate) fn start(log: &Option<LoopLog>) -> Self {
        Self(log.is_some().then(Instant::now))
    }
    pub(crate) fn record(self, log: &mut Option<LoopLog>, which: Loop) {
        if let (Some(start), Some(log)) = (self.0, log) {
            log.record(which, start.elapsed());
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Totals {
    turns: u32,
    work: Duration,
    worst: Duration,
}

/// Counts turns and the time they took, and says so every so often.
pub(crate) struct LoopLog {
    every: Duration,
    since: Instant,
    loops: [Totals; 4],
}
impl LoopLog {
    pub(crate) fn new(every: f64) -> Self {
        Self {
            every: Duration::from_secs_f64(every.max(0.1)),
            since: Instant::now(),
            loops: [Totals::default(); 4],
        }
    }
    pub(crate) fn record(&mut self, which: Loop, work: Duration) {
        let totals = &mut self.loops[which as usize];
        totals.turns += 1;
        totals.work += work;
        totals.worst = totals.worst.max(work);
    }
    /// The statistics of the interval just over, once it is, and a new one starts.
    pub(crate) fn due(&mut self, now: Instant, gpu: Option<String>) -> Option<String> {
        let elapsed = now.duration_since(self.since);
        if elapsed < self.every {
            return None;
        }
        let seconds = elapsed.as_secs_f64();
        let mut report = String::new();
        for which in Loop::ALL {
            let t = self.loops[which as usize];
            if t.turns == 0 {
                continue;
            }
            report.push_str(&format!(
                "[Engine] {}: {:.0} per second, {:.2} ms per step ({:.2} ms maximum)\n",
                which.name(),
                f64::from(t.turns) / seconds,
                t.work.as_secs_f64() * 1000. / f64::from(t.turns),
                t.worst.as_secs_f64() * 1000.,
            ));
        }
        if let Some(gpu) = gpu {
            report.push_str(&gpu);
        }
        self.since = now;
        self.loops = [Totals::default(); 4];
        Some(report.trim_end().to_owned())
    }
}

/// Writes a line to the log: standard error, or a browser's console.
pub(crate) fn log(line: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{line}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::log_1(&line.into());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_readback_keeps_padded_bgra_rows_in_display_order() {
        let pitch = horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let mut bytes = vec![0xcd; 2 * pitch as usize];
        bytes[..8].copy_from_slice(&[1, 2, 3, 255, 4, 5, 6, 255]);
        bytes[pitch as usize..][..8].copy_from_slice(&[7, 8, 9, 255, 10, 11, 12, 255]);
        for format in [
            horizon_gpu::TextureFormat::Bgra8Unorm,
            horizon_gpu::TextureFormat::Bgra8UnormSrgb,
        ] {
            assert_eq!(
                unpad(&bytes, 2, 2, pitch, Order::of(format).unwrap()),
                [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
            );
        }
    }
    #[test]
    fn quiet_capture_deadlines_follow_wall_time_and_keep_earlier_requests() {
        let mut s = Schedule::new(CaptureOptions {
            screenshots: Some(ShotPlan::parse("a.png@2+2x3")),
            quit_after: Some(7.),
            ..Default::default()
        });
        let mut c = SceneCommands::default();
        c.request_redraw_after(Duration::from_secs(1));
        s.advance(0., false, &mut c);
        assert_eq!(c.next_frame.take(), Some(Duration::from_secs(1)));
        s.advance(1., false, &mut c);
        assert_eq!(c.next_frame.take(), Some(Duration::from_secs(1)));
        for (now, delay, count) in [(2., 3, 1), (5., 2, 2)] {
            s.advance(now, false, &mut c);
            assert_eq!(c.next_frame.take(), Some(Duration::from_secs(delay)));
            assert_eq!(c.captures.len(), count);
        }
        assert_eq!(s.deadline(), Some(7.));
        s.advance(7., false, &mut c);
        assert!(c.exit);
    }
    #[test]
    fn a_picture_waits_for_shaders_but_not_for_ever() {
        let shots = |at: &str| Schedule::new(CaptureOptions { screenshots: Some(ShotPlan::parse(at)), ..Default::default() });
        let (mut s, mut c) = (shots("a.png@2+2x3"), SceneCommands::default());
        let mut taken = |s: &mut Schedule, now, lacks| {
            s.advance(now, lacks, &mut c);
            c.captures.len()
        };
        assert_eq!([(1., true), (2., true), (9., true), (9.5, false)].map(|(now, lacks)| taken(&mut s, now, lacks)), [0, 0, 0, 1]);
        assert_eq!([(10., false), (12.5, false)].map(|(now, lacks)| taken(&mut s, now, lacks)), [1, 2], "the next one comes three seconds after it");
        let mut s = shots("b.png@2");
        assert_eq!([(2., true), (61., true), (62., true)].map(|(now, lacks)| taken(&mut s, now, lacks)), [2, 2, 3]);
    }
    #[test]
    fn quit_before_shot_and_same_frame_shot_use_unclamped_elapsed() {
        for shot in [10., 4.] {
            let mut e = crate::GameEngine::new(Default::default()).with_capture(
                CaptureOptions::default()
                    .screenshot("a.png", shot)
                    .quit_after(4.),
            );
            assert_eq!(e.capture_deadline(), Some(4.));
            e.tick(4.);
            assert!(e.scenes.commands.exit);
            assert_eq!(e.scenes.commands.captures.len(), usize::from(shot == 4.));
            assert_eq!(e.capture_deadline(), None);
        }
    }

    #[test]
    fn a_set_frame_time_counts_whatever_the_frame_took() {
        let mut e = crate::GameEngine::new(Default::default()).with_capture(CaptureOptions {
            frame_time: Some(0.5),
            ..CaptureOptions::default().screenshot("a.png", 1.)
        });
        e.tick(9.);
        assert!(e.scenes.commands.captures.is_empty());
        e.tick(0.);
        assert_eq!(e.scenes.commands.captures.len(), 1);
    }

    #[test]
    fn spec_matches_the_csharp_grammar() {
        let one = ShotPlan::parse("a.png@3");
        assert_eq!((one.at, one.count), (3., 1));
        let series = ShotPlan::parse("dir/a.png@3+8x0.5");
        assert_eq!((series.at, series.count, series.every), (3., 8, 0.5));
        assert_eq!(series.path_of(2), PathBuf::from("dir/a_002.png"));
        assert_eq!(ShotPlan::parse("a.png").at, 2.);
    }

    #[test]
    fn args_ask_for_a_shot_and_leaving() {
        let o = CaptureOptions::default()
            .with_args(["--shot", "t.png", "--after", "20", "--vsync", "off"]);
        let plan = o.screenshots.unwrap();
        assert_eq!((plan.path, plan.at), (PathBuf::from("t.png"), 20.));
        assert!(o.quit_after_shots);
        assert_eq!(o.vsync, Some(false));
    }
}
