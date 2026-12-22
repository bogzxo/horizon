//! Framebuffer-backed checks. Each request owns a distinct receiver and a frozen case.
#[path = "checks/scaler_gpu.rs"]
mod scaler_gpu;
#[path = "checks/spatial_reference.rs"]
mod spatial_reference;
use crate::{
    GalleryScene, SceneKind,
    report::{CheckLog, CheckTally, TestChecks},
};
use horizon::{
    Capture, CaptureError,
    lighting::{Light2D, Lighting2D},
    prelude::*,
    presentation::*,
};
use horizon::{
    SubmittedFrame2D,
    pipeline2d::{CompositionMode2D, Renderer2DPath},
};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    scale: RenderScale2D,
    lit: bool,
    stripes: bool,
    tube: Option<(bool, bool)>,
    grid: Option<(f32, bool)>,
}
impl Case {
    fn native(name: &'static str) -> Self {
        Self {
            name,
            scale: RenderScale2D::native(),
            lit: false,
            stripes: false,
            tube: None,
            grid: None,
        }
    }
    fn presentation(self, size: [u32; 2]) -> Presentation2D {
        let mut p = if self.lit || self.tube.is_some() {
            Presentation2D::fancy()
        } else {
            Presentation2D::fast()
        };
        p.render_scale = self.scale;
        if self.name.starts_with("whole") {
            p.composition = CompositionMode2D::WholeFrameOffscreen;
        }
        if let Some((pixel_size, explicit)) = self.grid {
            p = p.with_crt(CrtParams2D {
                enabled: true,
                pixel_size,
                resolution: explicit.then_some([320, 180]),
                ..Default::default()
            });
        }
        if let Some((warp, resolved)) = self.tube {
            let mut crt = CrtParams2D::new();
            crt.enabled = true;
            crt.resolution = Some(if resolved {
                [size[0] / 4, size[1] / 4]
            } else {
                [size[0], size[1]]
            });
            crt.max_bloom = 0.;
            if !warp {
                crt.warp = [0.; 2];
            }
            p = p.with_crt(crt);
        }
        p
    }
}
struct Pending {
    after: u64,
    rx: Receiver<Result<Capture, CaptureError>>,
    age: f32,
    size: [u32; 2],
    density: f32,
}
pub struct Pictures {
    cellar: Option<super::worlds::Room>,
    blob: Option<Image>,
    first: Option<Capture>,
    kind: SceneKind,
    cases: Vec<Case>,
    index: usize,
    checks: TestChecks,
    pending: Option<Pending>,
    parity: Option<scaler_gpu::Pending>,
    parity_age: f32,
    baseline: Option<Metrics>,
    stripe_native: Option<Metrics>,
    cas_gradient: Option<f64>,
    warm: usize,
    original: Option<[u32; 2]>,
    resize: Option<(u64, [u32; 2], f32)>,
    resized: Option<[u32; 2]>,
}
#[derive(Clone, Copy)]
struct Metrics {
    world: f64,
    ui: f64,
    contrast: f64,
    quality: Option<(f64, f64)>,
    low: u8,
    high: u8,
}
fn measure(c: &Capture, quality: bool) -> Metrics {
    let (w, h) = (c.width as usize, c.height as usize);
    let mut low = 255;
    let mut high = 0;
    let mut sum = 0.;
    let mut diff = 0.;
    let mut count = 0.;
    for y in h / 3..h * 2 / 3 {
        let row = &c.rgba[y * w * 4..(y + 1) * w * 4];
        for x in w / 4..w * 3 / 4 {
            let v = row[x * 4];
            low = low.min(v);
            high = high.max(v);
            sum += v as f64;
            count += 1.;
            diff += v.abs_diff(row[x * 4 - 4]) as f64;
        }
    }
    let mut ui = 0.;
    let mut n = 0.;
    let (top, left) = if quality { (2, 5) } else { (81, 25) };
    for y in h * top / 100..h * (top + 8) / 100 {
        for x in w * left / 100..w * (left + 50) / 100 {
            ui += c.rgba[(y * w + x) * 4 + 1] as f64;
            n += 1.;
        }
    }
    Metrics {
        world: sum / count,
        ui: ui / n,
        contrast: diff / count,
        // RenderScaleQualityCheck.cs measures the world below the UI panel
        // and both gradient axes over the window-resolution text.
        quality: quality.then(|| {
            let world = region(c, [0., 1., 0.15, 1.], |x, y| luma(c, x, y));
            let edges = region(c, [0.01, 0.5, 0.01, 0.09], |x, y| {
                let here = luma(c, x, y);
                (luma(c, x + 1, y) - here).abs() + (luma(c, x, y + 1) - here).abs()
            });
            (world, edges)
        }),
        low,
        high,
    }
}
fn luma(c: &Capture, x: u32, y: u32) -> f64 {
    let i = ((y * c.width + x) * 4) as usize;
    (0.2126 * c.rgba[i] as f64 + 0.7152 * c.rgba[i + 1] as f64 + 0.0722 * c.rgba[i + 2] as f64)
        / 255.
}
fn region(c: &Capture, [x0, x1, y0, y1]: [f32; 4], sample: impl Fn(u32, u32) -> f64) -> f64 {
    let x = |p: f32| (p * c.width as f32) as u32;
    let y = |p: f32| (p * c.height as f32) as u32;
    let mut total = 0.;
    let mut n = 0.;
    for row in y(y0)..y(y1) {
        for col in x(x0)..x(x1) {
            total += sample(col, row);
            n += 1.;
        }
    }
    total / n
}
// RenderScaleCheck.cs samples the left 2..38% of the picture and the
// upper-right text. Exclude the last row and column from forward differences.
fn sharpness(c: &Capture, left: f64, right: f64, bottom: f64) -> f64 {
    let mut total = 0.;
    let mut n = 0;
    for y in 0..(c.height - 1).min((c.height as f64 * bottom) as u32) {
        for x in (c.width as f64 * left) as u32..(c.width as f64 * right) as u32 {
            let here = luma(c, x, y);
            total += (luma(c, x + 1, y) - here).abs() + (luma(c, x, y + 1) - here).abs();
            n += 1;
        }
    }
    total / n as f64
}

fn draw_scale_fixture(f: &mut Frame, v: Rect) {
    f.clear_color = Color::rgb(0.08, 0.09, 0.12);
    let right = v.width * 0.4;
    let mut x = 16.;
    while x < right {
        f.canvas.line(
            vec2(x, v.height - 16.),
            vec2(x + 40., 16.),
            1.,
            Color::rgb(0.9, 0.8, 0.3),
        );
        x += 6.;
    }
    let mut y = v.height - 16.;
    while y > 16. {
        let mut x = 16.;
        while x < right {
            f.canvas.circle(vec2(x, y), 1.5, Color::rgb(0.3, 0.8, 1.));
            x += 9.;
        }
        y -= 9.;
    }
    let font = Font::ui();
    let label = "Render scale
the quick brown fox
jumps over the lazy dog
0123456789 #%&@";
    let px = 24.;
    let x = v.width - 32. - font.measure(label, px).x;
    f.ui_canvas
        .text(&font, label, vec2(x, 32.), px, Color::WHITE);
}

/// The bars are constant along Y away from the overlay, so a short strip
/// has the same neighbourhood as the centre of the full scene. Keep the
/// actual X extent and rasterize the bar edges at scene pixel centres.
fn check_stripes(shot: &Capture, plan: &RenderScalePlan2D, mut check: impl FnMut(&str, bool)) {
    use crate::cas_reference::{Math, Plane, bilinear, cas_prepass, mean_channel, mean_square};
    let width = shot.width as usize;
    let sw = plan.scene_extent[0] as usize;
    let h = 20;
    let sh =
        ((h as f64 * plan.scene_extent[1] as f64 / shot.height as f64).round() as usize).max(1);
    let source = Plane::from_fn(sw, sh, |x, _| {
        let logical = ((2 * x + 1) * width) / (2 * sw);
        let grey = if logical % 4 < 2 { 217. } else { 38. } / 255.;
        [grey, grey, grey, 1.]
    });
    let expected = match plan.effective_scaler {
        Some(FrameScalerMode::Cas) if plan.active() => {
            cas_prepass(&source, width, h, plan.sharpness, Math::Header)
        }
        Some(FrameScalerMode::Fsr1) if plan.active() => {
            let intermediate;
            let src = if plan.prepass_extent.is_some() {
                let [w, h0] = crate::cas_reference::reach(width, h, sw, sh);
                intermediate = bilinear(&source, w, h0);
                &intermediate
            } else {
                &source
            };
            spatial_reference::fsr1(src, width, h, plan.sharpness)
        }
        Some(FrameScalerMode::Gsr1) if plan.active() => {
            spatial_reference::gsr1(&source, width, h, plan.sharpness)
        }
        Some(FrameScalerMode::Linear) if plan.active() => bilinear(&source, width, h),
        Some(FrameScalerMode::Point) if plan.active() => Plane::from_fn(width, h, |x, _| {
            source.pixel(((2 * x + 1) * sw) / (2 * width), 0)
        }),
        _ if !plan.active() => source,
        _ => {
            check("no reference for active scaler", false);
            return;
        }
    };
    let start = (shot.height as usize / 2 - h / 2) * width * 4;
    let strip = Plane::from_rgba8(width, h, &shot.rgba[start..start + width * h * 4]);
    let region = [0.25, 0.75, 0., 1.];
    let mean = |p| mean_channel(p, region, 0) * 255.;
    let energy = |p| mean_square(p, region, 0);
    let (actual, want) = (mean(&strip), mean(&expected));
    let (power, reference) = (energy(&strip), energy(&expected));
    let pixels = expected.to_rgba8();
    let mut worst = 0;
    let mut outside = 0;
    let mut low = 255;
    let mut high = 0;
    for y in 0..h {
        for x in width / 4..width * 3 / 4 {
            let i = (y * width + x) * 4;
            let mut error = 0;
            for c in i..i + 3 {
                let value = shot.rgba[start + c];
                low = low.min(value);
                high = high.max(value);
                error = error.max(value.abs_diff(pixels[c]));
            }
            worst = worst.max(error);
            outside += usize::from(error > 3);
        }
    }
    // RenderScaleCheck.GpuParity uses two byte levels at most for CAS,
    // and exact nearest texels. Bilinear includes sampler weight rounding.
    let limit = match plan.effective_scaler {
        _ if !plan.active() => 0,
        Some(FrameScalerMode::Point) => 0,
        Some(FrameScalerMode::Linear) => 1,
        Some(FrameScalerMode::Fsr1 | FrameScalerMode::Gsr1) => 3,
        _ => 2,
    };
    check(
        &format!("RGB worst error {worst}/255 vs reference, {outside} pixels beyond 3"),
        worst <= limit
            || (plan.active()
                && plan.effective_scaler == Some(FrameScalerMode::Gsr1)
                && outside * 100 <= 2 * h * (width * 3 / 4 - width / 4)),
    );
    check(
        &format!("mean {actual:.3} vs reference {want:.3}"),
        (actual - want).abs() <= 1.,
    );
    // One byte of rounding changes a squared value by at most 2/255.
    check(
        &format!("mean square {power:.5} vs reference {reference:.5}"),
        (power - reference).abs() <= 2. / 255.,
    );
    check(&format!("visible bar range {low}..{high}"), high > low);
}

impl Pictures {
    pub fn new(kind: SceneKind) -> Self {
        use SceneKind::*;
        let native = Case::native("native");
        let mut cases = vec![native];
        let mut checks = TestChecks::new(format!("{kind:?}"));
        match kind {
            CheckPipeline => {
                super::probes::pipeline(&mut checks);
                cases.push(Case {
                    name: "fancy",
                    lit: true,
                    ..native
                });
                cases.push(Case::native("fast again"));
            }
            CheckCrt => {
                cases.clear();
                for (name, warp, resolved) in [
                    ("flat", false, false),
                    ("flat warped", true, false),
                    ("scanlines", false, true),
                    ("scanlines warped", true, true),
                ] {
                    cases.push(Case {
                        name,
                        tube: Some((warp, resolved)),
                        ..native
                    });
                }
                for (name, warp) in [("sampling", false), ("sampling warped", true)] {
                    for scale in [0.75, 0.45] {
                        cases.push(Case {
                            name,
                            scale: RenderScale2D::at(scale),
                            tube: Some((warp, true)),
                            ..native
                        });
                    }
                }
                for (name, pixel_size, explicit) in [
                    ("wide", 2., false),
                    ("zoom", 4., false),
                    ("four-three", 2., false),
                    ("portrait", 4., false),
                    ("explicit", 2., true),
                ] {
                    for scale in [1., 0.75, 0.45] {
                        cases.push(Case {
                            name,
                            grid: Some((pixel_size, explicit)),
                            scale: if scale == 1. {
                                RenderScale2D::native()
                            } else {
                                RenderScale2D::at(scale)
                            },
                            lit: true,
                            ..native
                        });
                    }
                }
            }
            CheckQuality => {
                for (name, scale) in [
                    ("CAS 75%", RenderScale2D::at(0.75)),
                    ("CAS 50%", RenderScale2D::at(0.5)),
                    ("auto", RenderScale2D::auto()),
                    (
                        "FSR1 75%",
                        RenderScale2D::at(0.75).with_scaler(Some(FrameScalerMode::Fsr1)),
                    ),
                    (
                        "FSR1 50%",
                        RenderScale2D::at(0.5).with_scaler(Some(FrameScalerMode::Fsr1)),
                    ),
                    (
                        "auto FSR1",
                        RenderScale2D::auto().with_scaler(Some(FrameScalerMode::Fsr1)),
                    ),
                    (
                        "GSR1 75%",
                        RenderScale2D::at(0.75).with_scaler(Some(FrameScalerMode::Gsr1)),
                    ),
                    (
                        "GSR1 50%",
                        RenderScale2D::at(0.5).with_scaler(Some(FrameScalerMode::Gsr1)),
                    ),
                    (
                        "auto GSR1",
                        RenderScale2D::auto().with_scaler(Some(FrameScalerMode::Gsr1)),
                    ),
                    (
                        "bilinear 75%",
                        RenderScale2D::at(0.75).with_scaler(Some(FrameScalerMode::Linear)),
                    ),
                    (
                        "bilinear 50%",
                        RenderScale2D::at(0.5).with_scaler(Some(FrameScalerMode::Linear)),
                    ),
                    (
                        "auto bilinear",
                        RenderScale2D::auto().with_scaler(Some(FrameScalerMode::Linear)),
                    ),
                ] {
                    cases.push(Case {
                        name,
                        scale,
                        ..native
                    });
                }
                for case in &mut cases {
                    case.lit = true;
                }
                // Keep the lit native image as the reference. A final direct
                // draw separates missing tile art from lighting failures.
                cases.push(Case::native("cellar albedo"));
            }
            CheckScale => {
                use FrameScalerMode::*;
                for (name, scale, mode) in [
                    ("CAS 75%", 0.75, Cas),
                    ("CAS 50%", 0.5, Cas),
                    ("nearest 50%", 0.5, Point),
                    ("bilinear 50%", 0.5, Linear),
                    ("CAS 40%", 0.4, Cas),
                    ("FSR1 50%", 0.5, Fsr1),
                    ("GSR1 50%", 0.5, Gsr1),
                    ("FSR1 40%", 0.4, Fsr1),
                    ("GSR1 40%", 0.4, Gsr1),
                ] {
                    cases.push(Case {
                        name,
                        scale: RenderScale2D::at(scale).with_scaler(Some(mode)),
                        ..native
                    });
                }
                for (name, mode) in [("CAS fallback", Cas), ("FSR1 fallback", Fsr1)] {
                    cases.push(Case {
                        name,
                        scale: RenderScale2D::at(0.4)
                            .with_scaler(Some(mode))
                            .with_beyond_limit(UpscaleLimit::Bilinear),
                        ..native
                    });
                }
                for (name, mode) in [("FSR1 identity", Fsr1), ("GSR1 identity", Gsr1)] {
                    cases.push(Case {
                        name,
                        scale: RenderScale2D::at(1.).with_scaler(Some(mode)),
                        ..native
                    });
                }
                cases.push(Case {
                    name: "auto",
                    scale: RenderScale2D::auto(),
                    ..native
                });
                for (name, scale) in [
                    ("sharp CAS", RenderScale2D::at(0.5).with_sharpness(1.)),
                    ("whole 50%", RenderScale2D::at(0.5)),
                    ("whole 75%", RenderScale2D::at(0.75)),
                    ("resize", RenderScale2D::at(0.5)),
                ] {
                    cases.push(Case {
                        name,
                        scale,
                        ..native
                    });
                }
                // Exercise both fixtures at the original window size, then
                // keep the half-scale resize as the last pair before restore.
                let resize = cases.pop().expect("scale resize");
                cases.extend_from_within(..);
                let half = cases.len() / 2;
                for case in &mut cases[half..] {
                    case.stripes = true;
                }
                cases.extend([
                    resize,
                    Case {
                        stripes: true,
                        ..resize
                    },
                ]);
            }
            _ => unreachable!(),
        }
        let cellar = if matches!(kind, CheckQuality | CheckCrt) {
            match super::worlds::load(true) {
                Ok(room) => Some(room),
                Err(e) => {
                    checks.check(&format!("cellar setup: {e}"), false);
                    cases.clear();
                    checks.report();
                    None
                }
            }
        } else {
            None
        };
        let blob = if matches!(kind, CheckPipeline | CheckQuality | CheckCrt) {
            Some(
                Image::decode(
                    include_bytes!("../../../Horizon.Testing/Assets/examples/sprites/blob.png"),
                    horizon::graphics::Filter::Nearest,
                )
                .expect("pipeline blob.png"),
            )
        } else {
            None
        };
        Self {
            cellar,
            blob,
            first: None,
            kind,
            cases,
            index: 0,
            checks,
            pending: None,
            parity: None,
            parity_age: 0.,
            baseline: None,
            stripe_native: None,
            cas_gradient: None,
            warm: 0,
            original: None,
            resize: None,
            resized: None,
        }
    }
    // Wait for both the request acknowledgement and the viewport observed by this scene.
    fn ready(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) -> bool {
        use horizon::{ResizeResult, WindowSize};
        while self.index < self.cases.len() {
            let name = self.cases[self.index].name;
            let target = match name {
                "four-three" => [1200, 900],
                "portrait" => [900, 1000],
                "resize" => [1280, 720],
                _ => return true,
            };
            let observed = ctx.viewport.size().round().as_uvec2().to_array();
            if self.resized == Some(target) && observed == target {
                return true;
            }
            let status = ctx.commands.window_size();
            if self.resize.is_none() {
                self.original.get_or_insert(
                    (ctx.viewport.size() * ctx.scale_factor)
                        .round()
                        .as_uvec2()
                        .to_array(),
                );
                let id = ctx.commands.request_inner_size(WindowSize::Logical(target));
                #[cfg(target_arch = "wasm32")]
                if let Some(canvas) = web_canvas() {
                    let _ =
                        canvas.set_attribute("data-size", &format!("{}x{}", target[0], target[1]));
                }
                self.resize = Some((id, target, 0.));
                return false;
            }
            let (id, _, age) = self.resize.as_mut().unwrap();
            *age += dt;
            let ack = status.last_request == *id;
            let browser = cfg!(target_arch = "wasm32");
            if observed == target
                && (browser
                    || (ack
                        && status.result == ResizeResult::Observed
                        && status.physical
                            == (ctx.viewport.size() * ctx.scale_factor)
                                .round()
                                .as_uvec2()
                                .to_array()))
            {
                self.checks
                    .check(&format!("{name} observed viewport {observed:?}"), true);
                self.resize = None;
                self.resized = Some(target);
                self.warm = 0;
                return true;
            }
            if !browser
                && ack
                && matches!(
                    status.result,
                    ResizeResult::Constrained | ResizeResult::Unsupported
                )
            {
                self.checks.skip(
                    name,
                    &format!("Host returned {:?} at {observed:?}", status.result),
                );
            } else if *age >= 6. || (ack && status.result == ResizeResult::Invalid) {
                self.checks.check(
                    &format!(
                        "{name} resize request {id} did not reach {target:?}, observed {observed:?}"
                    ),
                    false,
                );
            } else {
                return false;
            }
            self.resize = None;
            while self
                .cases
                .get(self.index)
                .is_some_and(|case| case.name == name)
            {
                self.index += 1;
            }
            self.warm = 0;
        }
        self.restore(ctx);
        self.checks.report();
        false
    }
    fn inspect(
        &mut self,
        shot: Capture,
        size: [u32; 2],
        density: f32,
        submitted: &SubmittedFrame2D,
    ) {
        let case = self.cases[self.index];
        let prefix = if case.stripes { "stripes " } else { "" };
        let mut check = |what: &str, ok| {
            self.checks
                .check(&format!("{prefix}{} {what}", case.name), ok)
        };
        let valid = [shot.width, shot.height] == size
            && shot.width >= 32
            && shot.height >= 32
            && shot.rgba.len() == shot.width as usize * shot.height as usize * 4;
        check("physical window extent and RGBA byte count", valid);
        if !valid {
            return;
        }
        let stats = &submitted.stats;
        check(
            "submitted to the physical window",
            !submitted.offscreen && stats.output_extent == size,
        );
        check(
            "submitted world and overlay",
            stats.world_draws.draw_calls > 0 && stats.ui_draws.draw_calls > 0,
        );
        check("submitted lighting matches the case", stats.lit == case.lit);
        let Some(plan) = submitted.scale_plan.as_ref() else {
            check("missing render scale plan", false);
            return;
        };
        let expected = RenderScalePlan2D::compute(case.scale, size, density, 16384, None);
        check(
            "submitted world extent matches requested scale",
            stats.target_extent == plan.scene_extent
                && plan.scene_extent == expected.scene_extent
                && plan.output_extent == size,
        );
        check(
            "submitted scaler and sharpness",
            plan.effective_scaler == expected.effective_scaler
                && plan.sharpness == expected.sharpness,
        );
        if self.kind == SceneKind::CheckQuality && plan.active() {
            let [w, h] = plan.scene_extent;
            let [ow, oh] = plan.output_extent;
            let limited = matches!(
                plan.requested_scaler,
                Some(FrameScalerMode::Cas | FrameScalerMode::Fsr1)
            );
            let stretch = limited
                && !crate::cas_reference::supports_scaling(
                    ow as usize,
                    oh as usize,
                    w as usize,
                    h as usize,
                );
            check(
                "requested quality mode, fallback and prepass",
                plan.requested_scaler == plan.effective_scaler
                    && plan.fallback.is_none()
                    && plan.prepass_extent.is_some() == stretch,
            );
        }
        let mut m = measure(&shot, self.kind == SceneKind::CheckQuality);
        if self.kind == SceneKind::CheckScale && !case.stripes {
            m.world = sharpness(&shot, 0.02, 0.38, 1.);
            m.ui = sharpness(&shot, 0.62, 0.98, 0.5);
            check(
                &format!("world gradient {:.5}, text gradient {:.5}", m.world, m.ui),
                m.world > 0. && m.ui > 0.,
            );
            if case.name == "CAS 50%" {
                self.cas_gradient = Some(m.world);
            } else if case.name == "sharp CAS" {
                check(
                    "more sharpness is a sharper world",
                    self.cas_gradient.is_some_and(|v| m.world > v),
                );
            }
            if case.name == "resize" {
                check(
                    "half-size scene after resize",
                    plan.scene_extent == size.map(|v| v.div_ceil(2)),
                );
            } else if case.name.ends_with("identity") {
                check(
                    "native-size spatial mode leaves the entire fixture unchanged",
                    self.first
                        .as_ref()
                        .is_some_and(|native| native.rgba == shot.rgba),
                );
            } else if case.name != "native" && case.name != "auto" {
                check(
                    "scaled world has lower gradient",
                    self.baseline
                        .is_some_and(|base| m.world < base.world * 0.97),
                );
                if matches!(case.name, "CAS 75%" | "CAS 50%" | "whole 50%" | "whole 75%") {
                    let whole = case.name.starts_with("whole");
                    let error = self
                        .first
                        .as_ref()
                        .filter(|first| first.width == shot.width && first.height == shot.height)
                        .map(|first| {
                            region(&shot, [0.62, 0.98, 0., 0.3], |x, y| {
                                (luma(&shot, x, y) - luma(first, x, y)).abs()
                            })
                        });
                    check(
                        &format!("text error vs native {error:?}, whole frame {whole}"),
                        error.is_some_and(|e| if whole { e > 0.001 } else { e <= 0.001 }),
                    );
                    if !whole {
                        check(
                            "overlay gradient within 3 percent",
                            self.baseline
                                .is_some_and(|base| (m.ui - base.ui).abs() <= 0.03 * base.ui),
                        );
                    }
                }
            }
        }
        if case.stripes {
            check_stripes(&shot, plan, &mut check);
            if case.name == "native" {
                self.stripe_native = Some(m);
            }
        }
        let pixel =
            &shot.rgba[((shot.height / 2 * shot.width + shot.width / 2) * 4) as usize..][..4];
        check("opaque window", pixel[3] == 255);
        if case.grid.is_some() {
            let brightness = region(&shot, [0., 1., 0.15, 0.9], |x, y| luma(&shot, x, y));
            check(
                &format!(
                    "scale {:.2} full-band luma {brightness:.4}",
                    case.scale.scale
                ),
                brightness > 0.025,
            );
        }
        if let Some((brightness, edges)) = m.quality {
            // The central sprite and label can survive a missing map. Probe
            // the wall separately, away from both and from the lamp glows.
            let wall = region(&shot, [0.58, 0.73, 0.39, 0.53], |x, y| {
                (luma(&shot, x + 1, y) - luma(&shot, x, y)).abs()
            });
            check(
                &format!(
                    "brickwork varies across columns ({wall:.6}), centre red mean {:.2}, horizontal detail {:.3}",
                    m.world, m.contrast
                ),
                wall > 0.,
            );
            if !case.lit {
                check(
                    "unlit cellar has visible texture",
                    m.world > 6. && m.contrast > 0.1,
                );
                check(
                    "lighting changes the cellar",
                    self.baseline
                        .is_some_and(|base| (base.world - m.world).abs() > 1.),
                );
                return;
            }
            if let Some((world, gradient)) = self.baseline.and_then(|base| base.quality) {
                check(
                    &format!("full-band luma {brightness:.4} within 15 percent of {world:.4}"),
                    (brightness - world).abs() <= world * 0.15,
                );
                check(
                    &format!("native text gradient {edges:.5} within 3 percent of {gradient:.5}"),
                    (edges - gradient).abs() <= gradient * 0.03,
                );
            } else {
                check("native UI text has measurable edges", edges > 0.);
            }
        }
        match self.kind {
            SceneKind::CheckCrt => {
                check("CRT post pass submitted", stats.post_passes > 0);
                if let Some((pixel, explicit)) = case.grid {
                    let logical = size.map(|n| (n as f32 / density).round() as u32);
                    let crt = horizon::graphics::effects::CrtEffect::new().with_pixel_size(pixel);
                    let crt = if explicit {
                        crt.with_resolution(320, 180)
                    } else {
                        crt
                    };
                    check(
                        "logical grid independent of scene extent",
                        crt.resolve_resolution(logical)
                            == if explicit {
                                [320, 180]
                            } else {
                                logical.map(|n| (n as f32 / pixel).round() as u32)
                            },
                    );
                    check(
                        "cellar visible through tube",
                        m.world > 6.375 && m.high > m.low,
                    );
                } else if case.tube.unwrap().1 && case.scale.scale >= 0.5 {
                    check("resolvable scanlines", m.high - m.low > 12);
                } else {
                    check(
                        "undersampled grid suppresses modulation",
                        m.high - m.low <= 1,
                    );
                    check(
                        "flat field preserves brightness",
                        (m.world - 96.).abs() <= 1.,
                    );
                }
            }
            SceneKind::CheckPipeline => {
                check(
                    "actual render path",
                    if case.lit {
                        stats.path == Some(Renderer2DPath::DeferredFancy)
                    } else {
                        matches!(
                            stats.path,
                            Some(Renderer2DPath::OffscreenFast | Renderer2DPath::DirectForward)
                        )
                    },
                );
                let mean = region(&shot, [0., 1., 0., 1.], |x, y| luma(&shot, x, y));
                check(
                    "frame neither black nor blown out",
                    mean > 0.01 && mean < 0.9,
                );
                if case.lit {
                    let lamp = region(&shot, [0.475, 0.525, 0.5, 0.589], |x, y| luma(&shot, x, y));
                    let corner = region(&shot, [0.92, 0.99, 0.9, 0.99], |x, y| luma(&shot, x, y));
                    check("floor brighter beneath the lamp", lamp > corner + 0.03);
                }
                let differs = region(
                    &shot,
                    [404. / 1600., 596. / 1600., 354. / 900., 546. / 900.],
                    |x, y| {
                        if (luma(&shot, x, y) - luma(&shot, shot.width - 1 - x, y)).abs() > 0.06 {
                            1.
                        } else {
                            0.
                        }
                    },
                );
                check("idle sprite differs from mirrored floor", differs >= 0.08);
                let bright = region(&shot, [0., 0.30, 0., 0.12], |x, y| {
                    if luma(&shot, x, y) > 0.55 { 1. } else { 0. }
                });
                check(
                    "fixed label visible on dark floor",
                    bright > 0.002 && bright < 0.6,
                );
                if let Some(base) = self.baseline {
                    if case.lit {
                        check(
                            "light changes output",
                            (m.world - base.world).abs() > 4. && m.high - m.low > 15,
                        );
                    } else {
                        check(
                            "fast path restored",
                            self.first.as_ref().is_some_and(|first| {
                                first.width == shot.width
                                    && first.height == shot.height
                                    && region(&shot, [0., 1., 0., 1.], |x, y| {
                                        (luma(&shot, x, y) - luma(first, x, y)).abs()
                                    }) < 0.02
                            }),
                        );
                    }
                }
            }
            _ => {
                if self.kind == SceneKind::CheckQuality || case.stripes {
                    check("world and native UI visible", m.world > 6. && m.ui > 10.);
                }
                let base = if case.stripes {
                    self.stripe_native
                } else {
                    self.baseline
                };
                if case.name != "native" && !case.name.ends_with("identity") {
                    let Some(base) = base else {
                        check("missing native capture", false);
                        return;
                    };
                    if case.stripes {
                        // CAS filters squared values. Keep this historical
                        // encoded mean comparison distinct from pixel parity.
                        CheckLog::observe(format!(
                            "stripes {} mean {:.2}, native {:.2}, within 15 percent: {}",
                            case.name,
                            m.world,
                            base.world,
                            (m.world - base.world).abs() <= base.world * 0.15
                        ));
                    }
                    if self.kind == SceneKind::CheckQuality {
                        check(
                            "world brightness within 15 percent",
                            (m.world - base.world).abs() <= base.world * 0.15,
                        );
                    }
                    if self.kind == SceneKind::CheckQuality || case.stripes {
                        check(
                            "native UI within 3 percent",
                            (m.ui - base.ui).abs() <= base.ui * 0.03,
                        );
                    }
                    if case.name.starts_with("auto") {
                        check(
                            "auto short edge",
                            if plan.active() {
                                plan.scene_extent[0].min(plan.scene_extent[1]) == 720
                            } else {
                                size[0].min(size[1]) <= 720
                            },
                        );
                    } else {
                        check(
                            "smaller world target",
                            plan.active() && plan.scene_extent[0] < size[0],
                        );
                        if case.name.ends_with("fallback") {
                            check(
                                "reach limit falls back without a prepass",
                                plan.fallback.is_some()
                                    && plan.prepass_extent.is_none()
                                    && plan.effective_scaler == Some(FrameScalerMode::Linear),
                            );
                        } else {
                            check(
                                "requested scaler retained",
                                plan.requested_scaler == plan.effective_scaler,
                            );
                        }
                        if !case.name.ends_with("fallback")
                            && (case.name.starts_with("FSR1") || case.name.starts_with("GSR1"))
                        {
                            check(
                                "spatial prepass only beyond EASU reach",
                                plan.fallback.is_none()
                                    && plan.prepass_extent.is_some() == (case.name == "FSR1 40%"),
                            );
                        }
                        if case.name == "CAS 40%" {
                            check("CAS prepass", plan.prepass_extent.is_some());
                        }
                        if case.stripes && case.name == "bilinear 50%" {
                            check(
                                "fine detail attenuated by scaling",
                                m.contrast < base.contrast * 0.97,
                            );
                        }
                    }
                } else {
                    check(
                        "native draws at full resolution without a prepass or fallback",
                        !plan.active() && plan.prepass_extent.is_none() && plan.fallback.is_none(),
                    );
                    if case.stripes || self.kind == SceneKind::CheckQuality {
                        check(
                            "native detail present",
                            m.contrast > if case.stripes { 10. } else { 0.1 },
                        );
                    }
                }
            }
        }
        if self.index == 0 {
            self.baseline = Some(m);
            if matches!(self.kind, SceneKind::CheckPipeline | SceneKind::CheckScale) {
                self.first = Some(shot);
            }
        }
    }
}
#[cfg(target_arch = "wasm32")]
fn web_canvas() -> Option<web_sys::Element> {
    web_sys::window()?
        .document()?
        .get_element_by_id("horizon-canvas")
}
impl GalleryScene for Pictures {
    fn restore(&mut self, ctx: &mut Scene2DContext<'_>) {
        if let Some(size) = self.original.take() {
            ctx.commands
                .request_inner_size(horizon::WindowSize::Physical(size));
            #[cfg(target_arch = "wasm32")]
            if let Some(canvas) = web_canvas() {
                let _ = canvas.remove_attribute("data-size");
            }
        }
    }
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        if self.index >= self.cases.len() {
            return;
        }
        // Start on the presentation device. WebGPU mapAsync yields to the browser,
        // so delay the first capture until the independent readbacks have settled.
        if self.kind == SceneKind::CheckScale && self.index == 0 && self.parity_age >= 0. {
            if self.parity.is_none() {
                if let Some(gpu) = ctx
                    .world
                    .resources
                    .get::<horizon::graphics::GraphicsDevice>()
                {
                    self.parity = Some(scaler_gpu::start(gpu.clone()));
                } else {
                    self.parity_age += dt;
                    if self.parity_age < 8. {
                        return;
                    }
                    self.checks
                        .check("GPU parity missing presentation device", false);
                    self.parity_age = -1.;
                }
            }
            if let Some(rx) = self.parity.take() {
                self.parity_age += dt;
                match rx.try_recv() {
                    Ok(Ok(results)) => {
                        for (name, held) in results {
                            CheckLog::observe(name.clone());
                            self.checks.check(&name, held);
                        }
                    }
                    Ok(Err(e)) => self
                        .checks
                        .check(&format!("GPU parity readback failed {e}"), false),
                    Err(TryRecvError::Empty) if self.parity_age < 30. => {
                        self.parity = Some(rx);
                        return;
                    }
                    Err(e) => self.checks.check(
                        &format!("GPU parity timeout or dropped readback {e}"),
                        false,
                    ),
                }
                self.parity_age = -1.;
            }
        }
        if let Some(mut p) = self.pending.take() {
            p.age += dt;
            match p.rx.try_recv() {
                Ok(Ok(shot)) => {
                    if let Some(submitted) = ctx
                        .world
                        .resources
                        .get::<SubmittedFrame2D>()
                        .filter(|s| s.frame_id > p.after)
                    {
                        self.inspect(shot, p.size, p.density, submitted)
                    } else {
                        self.checks.check("no fresh submission for capture", false)
                    }
                }
                Ok(Err(e)) => self.checks.check(
                    &format!("{} readback {e:?}", self.cases[self.index].name),
                    false,
                ),
                Err(TryRecvError::Empty) if p.age < 8. => {
                    self.pending = Some(p);
                    return;
                }
                Err(_) => self
                    .checks
                    .check("capture timeout or disconnected callback", false),
            }
            self.index += 1;
            self.warm = 0;
            if self.index == self.cases.len() {
                self.restore(ctx);
                self.checks.report();
                return;
            }
        }
        if !self.ready(ctx, dt) {
            return;
        }
        if self.warm
            >= if matches!(self.kind, SceneKind::CheckPipeline | SceneKind::CheckCrt) {
                12
            } else {
                2
            }
        {
            let (tx, rx) = mpsc::channel();
            ctx.commands.capture_pixels(move |result| {
                let _ = tx.send(result);
            });
            self.pending = Some(Pending {
                after: ctx
                    .world
                    .resources
                    .get::<SubmittedFrame2D>()
                    .map_or(0, |s| s.frame_id),
                rx,
                age: 0.,
                size: (ctx.viewport.size() * ctx.scale_factor)
                    .round()
                    .as_uvec2()
                    .to_array(),
                density: ctx.scale_factor,
            });
        }
    }
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, f: &mut Frame) {
        if self.cases.is_empty() {
            return;
        }
        let i = self.index.min(self.cases.len() - 1);
        let case = self.cases[i];
        let v = ctx.viewport;
        f.presentation =
            case.presentation((v.size() * ctx.scale_factor).round().as_uvec2().to_array());
        self.warm += 1;
        match self.kind {
            SceneKind::CheckQuality => {
                self.cellar
                    .as_mut()
                    .unwrap()
                    .fixture(ctx, f, self.blob.as_ref().unwrap(), 2.);
                if !case.lit {
                    f.lighting = None;
                }
                f.ui_canvas.fill_rect(
                    Rect::new(0., 0., v.width * 0.6, v.height * 0.12),
                    Color::rgb(0.08, 0.08, 0.1),
                );
                let _ = f.ui_canvas.text(
                    &Font::ui(),
                    "Render scale quality, native UI 0123456789",
                    vec2(24., v.height * 0.06 - 10.5),
                    21.,
                    Color::WHITE,
                );
            }
            SceneKind::CheckCrt if case.grid.is_some() => self.cellar.as_mut().unwrap().fixture(
                ctx,
                f,
                self.blob.as_ref().unwrap(),
                case.grid.unwrap().0,
            ),
            SceneKind::CheckCrt => f.canvas.fill_rect(v, Color::rgb8(96, 96, 96)),
            SceneKind::CheckPipeline => {
                f.canvas.fill_rect(v, Color::rgb(0.25, 0.26, 0.30));
                let (sx, sy) = (v.width / 1600., v.height / 900.);
                f.canvas.sprite(
                    self.blob.as_ref().unwrap(),
                    Rect::new(0., 0., 16., 16.),
                    Rect::new(404. * sx, 354. * sy, 192. * sx, 192. * sy),
                    Color::WHITE,
                );
                let _ = f.ui_canvas.text(
                    &Font::ui(),
                    "Fast and fancy, 2D",
                    vec2(24. * sx, 55. * sy),
                    28. * sy,
                    Color::WHITE,
                );
                let mut l = Lighting2D::new(Vec3::splat(0.08));
                l.add_light(Light2D::point(
                    v.center() - vec2(0., 40. * sy),
                    vec3(1., 0.95, 0.85),
                    560. * sy,
                    1.6,
                ));
                f.lighting = Some((l, v));
            }
            SceneKind::CheckScale if !case.stripes => draw_scale_fixture(f, v),
            _ => {
                f.canvas.fill_rect(v, Color::rgb(0.15, 0.15, 0.15));
                let px = 1. / ctx.scale_factor;
                for x in (0..(v.width * ctx.scale_factor) as usize).step_by(4) {
                    f.canvas.fill_rect(
                        Rect::new(x as f32 * px, 0., px * 2., v.height),
                        Color::rgb(0.85, 0.85, 0.85),
                    );
                }
                f.ui_canvas.fill_rect(
                    Rect::new(0., v.height * 0.8, v.width, v.height * 0.1),
                    Color::rgb(0.1, 0.8, 0.2),
                );
            }
        }
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        // The counter changes on every case and would contaminate the
        // byte-for-byte comparison of the native and 1:1 spatial frames.
        if matches!(
            self.kind,
            SceneKind::CheckPipeline | SceneKind::CheckQuality | SceneKind::CheckScale
        ) {
            return;
        }
        let _ = f.ui_canvas.text(
            &Font::ui(),
            &format!(
                "{:?}  {} / {}   {} failures",
                self.kind,
                self.index,
                self.cases.len(),
                self.checks.failed()
            ),
            vec2(24., 80.),
            16.,
            Color::WHITE,
        );
    }
    fn tally(&self) -> Option<CheckTally> {
        Some(self.checks.tally(self.index == self.cases.len()))
    }
}
